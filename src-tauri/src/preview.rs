use super::*;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::sync::Arc;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    High,
    Balanced,
    Economy,
}

impl Quality {
    fn profile(self) -> (i32, i32, i32) {
        match self {
            Self::High => (1920, 1080, 30),
            Self::Balanced => (1280, 720, 30),
            Self::Economy => (960, 540, 15),
        }
    }
}

struct Target {
    screen: String,
    area: String,
    size: (i32, i32),
}
impl Target {
    fn new(screen: &Screen, area: &str) -> Result<Self> {
        let (w, h, area) = geometry(screen, area)?;
        if w <= 0 || h <= 0 {
            return Err("Invalid display size".into());
        }
        Ok(Self {
            screen: screen.name.clone(),
            area,
            size: (w, h),
        })
    }
    fn dimensions(&self, quality: Quality) -> (i32, i32) {
        let (mw, mh, _) = quality.profile();
        let (w, h) = self.size;
        let scale = (mw as f64 / w as f64).min(mh as f64 / h as f64).min(1.);
        let fit = |n: i32| ((n as f64 * scale).round() as i32).max(1);
        (fit(w), fit(h))
    }
    fn command(&self, quality: Quality) -> Command {
        let (w, h) = self.dimensions(Quality::High);
        let (_, _, fps) = quality.profile();
        let filter = format!("fps={fps},scale={w}:{h}:flags=lanczos");
        let mut cmd = Command::new("wf-recorder");
        cmd.args([
            "-o",
            &self.screen,
            "-D",
            "-c",
            "rawvideo",
            "-F",
            &filter,
            "-x",
            "bgr0",
            "-m",
            "rawvideo",
            "-y",
            "-f",
            "/dev/stdout",
        ]);
        if !self.area.is_empty() {
            cmd.args(["-g", &self.area]);
        }
        cmd
    }
}

#[derive(Default, Clone, Copy, Deserialize, PartialEq)]
pub struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct Frame {
    pixels: Vec<u8>,
    output: (i32, i32),
    size: (i32, i32),
    id: u64,
}
#[derive(Default)]
struct Session {
    id: u64,
    source: Option<(String, String)>,
    latest: Option<Frame>,
    spare: Vec<u8>,
    bounds: Bounds,
    error: String,
    painted: u64,
    source_revision: u64,
}
#[derive(Default)]
pub struct Preview {
    session: Mutex<Session>,
    gate: Mutex<()>,
    wake: std::sync::OnceLock<async_channel::Sender<()>>,
}
impl Preview {
    // Only a wakeup crosses the thread boundary. Slow compositing can never
    // accumulate a queue of frame buffers or keep waking an idle window.
    fn notify(&self) {
        if let Some(tx) = self.wake.get() {
            let _ = tx.try_send(());
        }
    }
    pub fn cancel(&self) {
        let mut s = self.session.lock().unwrap();
        s.id += 1;
        s.source = None;
        s.latest = None;
        s.spare = vec![];
    }
    fn valid(&self, id: u64) -> bool {
        let s = self.session.lock().unwrap();
        s.id == id && s.source.is_some()
    }
    fn fail(&self, id: u64, e: String) {
        let mut s = self.session.lock().unwrap();
        if s.id == id {
            s.error = e;
            s.source = None;
            s.latest = None;
            s.spare.clear();
            self.notify();
        }
    }
}

#[tauri::command]
pub fn preview_set(
    state: tauri::State<Arc<Preview>>,
    screen: String,
    region: String,
    quality: Quality,
) -> Result<u64> {
    let mut session = state.session.lock().unwrap();
    session.id += 1;
    session.painted = 0;
    session.error.clear();
    let id = session.id;
    let source = (!screen.is_empty()).then(|| (screen.clone(), region.clone()));
    session.latest = None;
    if session.source != source {
        session.source_revision += 1;
        session.spare = vec![];
    }
    session.source = source;
    drop(session);
    state.notify();
    if screen.is_empty() {
        return Ok(id);
    }
    let preview = state.inner().clone();
    thread::spawn(move || {
        let _guard = preview.gate.lock().unwrap();
        if !preview.valid(id) {
            return;
        }
        let run = || {
            let displays = screens()?;
            let output = displays
                .iter()
                .find(|s| s.name == screen)
                .ok_or("Display disconnected")?;
            let target = Target::new(output, &region)?;
            stream(&target, quality, &preview, id)
        };
        if let Err(e) = run() {
            preview.fail(id, e)
        }
    });
    Ok(id)
}

#[tauri::command]
pub fn preview_bounds(state: tauri::State<Arc<Preview>>, bounds: Bounds) {
    state.session.lock().unwrap().bounds = bounds;
    state.notify();
}
#[tauri::command]
pub fn preview_status(state: tauri::State<Arc<Preview>>) -> (u64, u64, String) {
    let s = state.session.lock().unwrap();
    (s.id, s.painted, s.error.clone())
}

fn stream(target: &Target, quality: Quality, preview: &Preview, id: u64) -> Result<()> {
    let size = target.dimensions(Quality::High);
    let output = target.dimensions(quality);
    let mut cmd = target.command(quality);
    if !preview.valid(id) {
        return Ok(());
    }
    tie_to_worker(&mut cmd);
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("wf-recorder: {e}"))?;
    let mut pipe = child.stdout.take().unwrap();
    // A larger Linux pipe reduces wakeups. Default capacity also works.
    unsafe {
        libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 1024 * 1024);
    }
    let result = (|| {
        let mut pixels = vec![0; (size.0 * size.1 * 4) as usize];
        let mut fd = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let mut last = Instant::now();
        let mut filled = 0;
        while preview.valid(id) {
            if last.elapsed() > Duration::from_secs(3) {
                return Err("Preview timed out".into());
            }
            // The pipe has a single reader and stays open across poll.
            match unsafe { libc::poll(&mut fd, 1, 30) } {
                -1 => return Err(err(std::io::Error::last_os_error())),
                0 => continue,
                _ => {}
            }
            let n = pipe.read(&mut pixels[filled..]).map_err(err)?;
            if n == 0 {
                return Err("Preview stopped. Check the display and wf-recorder.".into());
            }
            filled += n;
            if filled == pixels.len() {
                let mut s = preview.session.lock().unwrap();
                if s.id != id {
                    break;
                }
                let frame = Frame {
                    pixels,
                    size,
                    id,
                    output,
                };
                pixels = s
                    .latest
                    .replace(frame)
                    .map(|old| old.pixels)
                    .unwrap_or_else(|| std::mem::take(&mut s.spare));
                drop(s);
                preview.notify();
                pixels.resize((size.0 * size.1 * 4) as usize, 0);
                filled = 0;
                last = Instant::now();
            }
        }
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[repr(C)]
#[derive(Default)]
struct Surface {
    texture: u32,
    source: u32,
    width: i32,
    height: i32,
}
#[repr(C)]
#[derive(Default)]
struct Renderer {
    raw: Surface,
    scaled: Surface,
}
extern "C" {
    fn preview_draw(
        r: *mut Renderer,
        data: *const u8,
        w: i32,
        h: i32,
        tw: i32,
        th: i32,
        vw: i32,
        vh: i32,
    ) -> i32;
    fn preview_release(r: *mut Renderer);
}

pub fn install(window: tauri::WebviewWindow, state: Arc<Preview>) -> tauri::Result<()> {
    use gtk::{glib, prelude::*};
    let win = window.gtk_window()?;
    let base = win.child().expect("GTK content");
    let overlay = gtk::Overlay::new();
    win.remove(&base);
    overlay.add(&base);
    win.add(&overlay);
    let area = gtk::GLArea::new();
    area.set_required_version(3, 2);
    area.set_use_es(false);
    area.set_auto_render(false);
    area.set_halign(gtk::Align::Start);
    area.set_valign(gtk::Align::Start);
    area.set_no_show_all(true);
    overlay.add_overlay(&area);
    overlay.set_overlay_pass_through(&area, true);
    overlay.show_all();
    let renderer = std::rc::Rc::new(std::cell::RefCell::new(Renderer::default()));
    let gl = renderer.clone();
    area.connect_unrealize(move |widget| {
        widget.make_current();
        if widget.error().is_none() {
            // The IDs belong to this GLArea's current context.
            unsafe { preview_release(&mut *gl.borrow_mut()) }
        }
    });
    let paint = state.clone();
    area.connect_render(move |widget, _| {
        let frame = paint.session.lock().unwrap().latest.take();
        if let Some(frame) = frame {
            let (w, h) = frame.size;
            let scale = widget.scale_factor();
            // A complete BGR0 frame remains borrowed for the synchronous upload.
            assert_eq!(frame.pixels.len(), (w * h * 4) as usize);
            let ok = unsafe {
                preview_draw(
                    &mut *renderer.borrow_mut(),
                    frame.pixels.as_ptr(),
                    w,
                    h,
                    frame.output.0,
                    frame.output.1,
                    widget.allocated_width() * scale,
                    widget.allocated_height() * scale,
                )
            };
            if ok == 0 {
                paint.fail(frame.id, "OpenGL preview unavailable".into());
            } else {
                let mut s = paint.session.lock().unwrap();
                if s.id == frame.id {
                    s.painted += 1;
                    s.spare = frame.pixels;
                }
            }
        }
        glib::Propagation::Stop
    });
    let weak = area.downgrade();
    let mut previous = Bounds::default();
    let mut revision = 0;
    let (wake, events) = async_channel::bounded(1);
    state.wake.set(wake).expect("one GTK preview");
    let state = Arc::downgrade(&state);
    glib::MainContext::default().spawn_local(async move {
        while events.recv().await.is_ok() {
            let Some(state) = state.upgrade() else { break };
            let Some(area) = weak.upgrade() else {
                break;
            };
            let s = state.session.lock().unwrap();
            let switched = revision != s.source_revision;
            revision = s.source_revision;
            let (id, b, active, new) = (s.id, s.bounds, s.source.is_some(), s.latest.is_some());
            drop(s);
            if switched || !active || b.width <= 0 || b.height <= 0 {
                if area.is_visible() {
                    area.hide()
                }
            }
            if active && new && b.width > 0 && b.height > 0 {
                if b != previous {
                    area.set_margin_start(b.x);
                    area.set_margin_top(b.y);
                    area.set_size_request(b.width, b.height);
                    previous = b;
                }
                if !area.is_visible() {
                    area.show()
                }
                if let Some(e) = area.error() {
                    state.fail(id, format!("OpenGL preview: {e}"))
                } else {
                    area.queue_render()
                }
            }
        }
    });
    Ok(())
}
