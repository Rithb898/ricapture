mod direct;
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
    offset: Option<(i32, i32)>,
    size: (i32, i32),
}
impl Target {
    fn new(screen: &Screen, area: &str) -> Result<Self> {
        let (w, h, area) = geometry(screen, area)?;
        if w <= 0 || h <= 0 {
            return Err("Invalid display size".into());
        }
        let offset = area
            .split_once(' ')
            .and_then(|(xy, _)| xy.split_once(','))
            .map(|(x, y)| {
                (
                    x.parse::<i32>().unwrap() - screen.x,
                    y.parse::<i32>().unwrap() - screen.y,
                )
            });
        Ok(Self {
            offset,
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
    // Keep the pipe at native size up to 1080p. On this Intel laptop CPU
    // downscaling cost more than passing the full frame to the GPU.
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
    dma: Option<Arc<direct::Buffer>>,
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
    import_failed: bool,
    direct: bool,
    painted: u64,
    source_revision: u64,
}
impl Session {
    fn select(&mut self, source: Option<(String, String)>) -> u64 {
        self.id += 1;
        self.painted = 0;
        self.import_failed = false;
        self.direct = false;
        self.error.clear();
        self.latest = None;
        // A quality switch keeps the last texture on screen. Changing the
        // captured pixels invalidates it, even if no new frame arrives.
        if self.source != source {
            self.source_revision += 1;
            self.spare = vec![];
        }
        self.source = source;
        self.id
    }

    fn publish(&mut self, frame: Frame) -> Option<Vec<u8>> {
        if frame.id != self.id || self.source.is_none() {
            return None;
        }
        // At most one complete frame waits for GTK. Reuse the displaced
        // buffer immediately when capture is faster than rendering.
        Some(
            self.latest
                .replace(frame)
                .map(|old| old.pixels)
                .unwrap_or_else(|| std::mem::take(&mut self.spare)),
        )
    }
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
        self.session.lock().unwrap().select(None);
        self.notify();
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
    let source = (!screen.is_empty()).then(|| (screen.clone(), region.clone()));
    let id = state.session.lock().unwrap().select(source);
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
            if let Some(key) = screen.strip_prefix("window:") {
                let (child, size) =
                    window::launch_window(key, quality.profile().2 as u32, Path::new("/dev/null"))?;
                let target = Target {
                    screen,
                    area: String::new(),
                    offset: None,
                    size,
                };
                return consume(child, size, target.dimensions(quality), &preview, id, true);
            }
            let displays = screens()?;
            let output = displays
                .iter()
                .find(|s| s.name == screen)
                .ok_or("Display disconnected")?;
            let target = Target::new(output, &region)?;
            if let Err(reason) = direct::run(&target, quality, &preview, id) {
                if preview.valid(id) {
                    eprintln!("Native preview unavailable ({reason}), using wf-recorder");
                    return stream(&target, quality, &preview, id);
                }
            }
            Ok(())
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
pub fn preview_status(state: tauri::State<Arc<Preview>>) -> (u64, u64, String, bool) {
    let s = state.session.lock().unwrap();
    (s.id, s.painted, s.error.clone(), s.direct)
}

fn stream(target: &Target, quality: Quality, preview: &Preview, id: u64) -> Result<()> {
    let size = target.dimensions(Quality::High);
    let output = target.dimensions(quality);
    let mut cmd = target.command(quality);
    if !preview.valid(id) {
        return Ok(());
    }
    tie_to_worker(&mut cmd);
    let child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("wf-recorder: {e}"))?;
    consume(child, size, output, preview, id, false)
}
fn consume(
    mut child: Child,
    size: (i32, i32),
    output: (i32, i32),
    preview: &Preview,
    id: u64,
    window: bool,
) -> Result<()> {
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
                if window {
                    return Err("Window closed or resized. Select it again.".into());
                }
                return Err("Preview stopped. Check the display and wf-recorder.".into());
            }
            filled += n;
            if filled == pixels.len() {
                let frame = Frame {
                    pixels,
                    dma: None,
                    size,
                    id,
                    output,
                };
                let Some(recycled) = preview.session.lock().unwrap().publish(frame) else {
                    break;
                };
                pixels = recycled;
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
        fd: i32,
        stride: u32,
        format: u32,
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
    // Damage-driven capture may have no new frame during a window resize.
    // Redraw from the private GL texture only for the same source.
    let retained = std::cell::Cell::new(None::<(u64, i32, i32, i32, i32)>);
    area.connect_render(move |widget, _| {
        let (frame, revision) = {
            let mut s = paint.session.lock().unwrap();
            (s.latest.take(), s.source_revision)
        };
        let scale = widget.scale_factor();
        let vw = widget.allocated_width() * scale;
        let vh = widget.allocated_height() * scale;
        if vw <= 0 || vh <= 0 {
            return glib::Propagation::Stop;
        }

        if let Some(frame) = frame {
            let (w, h) = frame.size;
            // The EGL import or BGR0 upload completes before releasing this frame.
            let (fd, stride, format) = if let Some(b) = &frame.dma {
                (b.fd.as_raw_fd(), b.stride, b.format)
            } else {
                assert_eq!(frame.pixels.len(), (w * h * 4) as usize);
                (-1, 0, 0)
            };
            let ok = unsafe {
                preview_draw(
                    &mut *renderer.borrow_mut(),
                    frame.pixels.as_ptr(),
                    fd,
                    stride,
                    format,
                    w,
                    h,
                    frame.output.0,
                    frame.output.1,
                    vw,
                    vh,
                )
            };
            if ok == 0 && frame.dma.is_some() {
                let mut session = paint.session.lock().unwrap();
                if session.id == frame.id {
                    session.import_failed = true;
                }
            } else if ok == 0 {
                paint.fail(frame.id, "OpenGL preview unavailable".into());
            } else {
                let mut s = paint.session.lock().unwrap();
                if s.id == frame.id {
                    retained.set(Some((revision, w, h, frame.output.0, frame.output.1)));
                    s.direct = frame.dma.is_some();
                    s.painted += 1;
                    s.spare = frame.pixels;
                }
            }
        } else if let Some((old, w, h, tw, th)) = retained.get() {
            if old == revision && renderer.borrow().raw.texture != 0 {
                // Null selects a redraw without reading CPU memory.
                unsafe {
                    preview_draw(
                        &mut *renderer.borrow_mut(),
                        std::ptr::null(),
                        -1,
                        0,
                        0,
                        w,
                        h,
                        tw,
                        th,
                        vw,
                        vh,
                    );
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
            if (switched || !active || b.width <= 0 || b.height <= 0) && area.is_visible() {
                area.hide();
            }
            if active
                && (new || (area.is_visible() && b != previous))
                && b.width > 0
                && b.height > 0
            {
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

#[cfg(test)]
mod tests {
    use super::*;
    fn screen() -> Screen {
        Screen {
            name: "TEST-1".into(),
            width: 1920,
            height: 1080,
            x: -1920,
            y: 0,
            scale: 1.,
            transform: 0,
        }
    }
    #[test]
    fn quality_caps_preserve_aspect_and_small_regions() {
        let full = Target::new(&screen(), "").unwrap();
        let crop = Target::new(&screen(), "-1800,50 801x601").unwrap();
        assert_eq!(crop.offset, Some((120, 50)));
        assert_eq!(full.offset, None);
        for (q, w, h, fps) in [
            (Quality::High, 1920, 1080, 30),
            (Quality::Balanced, 1280, 720, 30),
            (Quality::Economy, 960, 540, 15),
        ] {
            assert_eq!(full.dimensions(q), (w, h));
            let cmd = crop.command(q);
            let args = cmd
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.windows(2).any(|a| a == ["-o", "TEST-1"]));
            assert!(args.windows(2).any(|a| a == ["-g", "-1800,50 800x600"]));
            assert!(args
                .iter()
                .any(|a| a.starts_with(&format!("fps={fps},scale=800:600"))));
            assert!(args.contains(&"bgr0"));
            assert!(!args
                .iter()
                .any(|a| a.starts_with("-a") || a.contains("audio")));
        }
        assert_eq!(crop.dimensions(Quality::High), (800, 600));
        assert_eq!(crop.dimensions(Quality::Economy), (720, 540));
        let portrait = Target::new(&screen(), "-1920,0 540x1080").unwrap();
        assert_eq!(portrait.dimensions(Quality::Balanced), (360, 720));
        let ultrawide = Target::new(
            &Screen {
                width: 3840,
                ..screen()
            },
            "",
        )
        .unwrap();
        assert_eq!(ultrawide.dimensions(Quality::High), (1920, 540));
    }
    fn test_frame(id: u64, value: u8) -> Frame {
        Frame {
            id,
            size: (1, 1),
            output: (1, 1),
            pixels: vec![value; 4],
            dma: None,
        }
    }
    #[test]
    fn newest_frame_replaces_pending_and_old_workers_are_rejected() {
        let mut s = Session::default();
        let source = Some(("TEST-1".to_string(), String::new()));
        let first = s.select(source.clone());
        let revision = s.source_revision;
        assert!(s.publish(test_frame(first, 1)).unwrap().is_empty());
        assert_eq!(s.publish(test_frame(first, 2)).unwrap(), [1; 4]);
        assert_eq!(s.latest.as_ref().unwrap().pixels, [2; 4]);
        let second = s.select(source);
        assert!(s.latest.is_none());
        assert_eq!(revision, s.source_revision);
        assert!(s.publish(test_frame(first, 3)).is_none());
        assert!(s.publish(test_frame(second, 4)).is_some());
        s.select(Some(("TEST-1".into(), "0,0 100x100".into())));
        assert_ne!(revision, s.source_revision);
        assert!(s.latest.is_none());
        let off = s.select(None);
        assert!(s.publish(test_frame(off, 5)).is_none());
    }
    #[test]
    fn render_wakeups_coalesce() {
        let state = Preview::default();
        let (tx, rx) = async_channel::bounded(1);
        state.wake.set(tx).unwrap();
        for _ in 0..1000 {
            state.notify()
        }
        assert_eq!(rx.len(), 1);
        state.cancel();
        assert!(!state.valid(0));
    }
}
