// Window-only path. This client deliberately never binds wl_output.
use super::*;
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd},
        unix::fs::FileExt,
    },
};
use wayland_client::{
    delegate_noop,
    protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list,
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1 as source,
        ext_image_capture_source_v1 as image,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as manager,
        ext_image_copy_capture_session_v1 as session,
    },
};
type Handle = handle::ExtForeignToplevelHandleV1;
type List = list::ExtForeignToplevelListV1;
type Capture = session::ExtImageCopyCaptureSessionV1;
type Frame = frame::ExtImageCopyCaptureFrameV1;
#[derive(Default)]
struct Client {
    windows: Vec<(Handle, Source)>,
    selected: Option<Handle>,
    source: Option<source::ExtForeignToplevelImageCaptureSourceManagerV1>,
    manager: Option<manager::ExtImageCopyCaptureManagerV1>,
    shm: Option<wl_shm::WlShm>,
    size: (i32, i32),
    format: Option<wl_shm::Format>,
    ready: bool,
    failed: bool,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = e
        {
            match interface.as_str() {
                "ext_foreign_toplevel_list_v1" => {
                    r.bind::<List, _, _>(name, 1, q, ());
                }
                "ext_foreign_toplevel_image_capture_source_manager_v1" => {
                    s.source = Some(r.bind(name, 1, q, ()))
                }
                "ext_image_copy_capture_manager_v1" => s.manager = Some(r.bind(name, 1, q, ())),
                "wl_shm" => s.shm = Some(r.bind(name, 1, q, ())),
                _ => {}
            }
        }
    }
}
impl Dispatch<List, ()> for Client {
    wayland_client::event_created_child!(Client,List,[list::EVT_TOPLEVEL_OPCODE => (Handle,())]);
    fn event(
        s: &mut Self,
        _: &List,
        e: list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let list::Event::Toplevel { toplevel } = e {
            s.windows.push((
                toplevel,
                Source {
                    name: String::new(),
                    description: String::new(),
                },
            ))
        }
    }
}
impl Dispatch<Handle, ()> for Client {
    fn event(
        s: &mut Self,
        h: &Handle,
        e: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some((_, item)) = s.windows.iter_mut().find(|(a, _)| a == h) {
            match e {
                handle::Event::Identifier { identifier } => item.name = identifier,
                handle::Event::Title { title } => item.description = title,
                handle::Event::AppId { app_id } if item.description.is_empty() => {
                    item.description = app_id
                }
                handle::Event::Closed => {
                    if s.selected.as_ref() == Some(h) {
                        s.failed = true;
                    }
                    s.windows.retain(|(a, _)| a != h);
                    h.destroy()
                }
                _ => {}
            }
        }
    }
}
impl Dispatch<Capture, ()> for Client {
    fn event(
        s: &mut Self,
        _: &Capture,
        e: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            session::Event::BufferSize { width, height } => s.size = (width as i32, height as i32),
            session::Event::ShmFormat {
                format:
                    wayland_client::WEnum::Value(
                        f @ (wl_shm::Format::Xrgb8888
                        | wl_shm::Format::Argb8888
                        | wl_shm::Format::Xbgr8888
                        | wl_shm::Format::Abgr8888),
                    ),
            } => s.format = Some(f),
            session::Event::Stopped => s.failed = true,
            _ => {}
        }
    }
}
impl Dispatch<Frame, ()> for Client {
    fn event(
        s: &mut Self,
        _: &Frame,
        e: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            frame::Event::Ready => s.ready = true,
            frame::Event::Failed { .. } => s.failed = true,
            frame::Event::Transform { transform } if u32::from(transform) != 0 => s.failed = true,
            _ => {}
        }
    }
}
delegate_noop!(Client:ignore source::ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(Client:ignore image::ExtImageCaptureSourceV1);
delegate_noop!(Client:ignore manager::ExtImageCopyCaptureManagerV1);
delegate_noop!(Client:ignore wl_shm::WlShm);
delegate_noop!(Client:ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client:ignore wl_buffer::WlBuffer);

fn connect() -> Result<(Client, Connection, wayland_client::EventQueue<Client>)> {
    let c = Connection::connect_to_env().map_err(err)?;
    let mut q = c.new_event_queue();
    let mut s = Client::default();
    c.display().get_registry(&q.handle(), ());
    for _ in 0..2 {
        q.roundtrip(&mut s).map_err(err)?;
    }
    if s.source.is_none() || s.manager.is_none() {
        return Err("Compositor does not support window capture".into());
    }
    Ok((s, c, q))
}
#[tauri::command]
pub async fn windows() -> Result<Vec<Source>> {
    Ok(connect()?
        .0
        .windows
        .into_iter()
        .map(|(_, v)| v)
        .filter(|v| !v.name.is_empty())
        .collect())
}

// One isolated helper owns the Wayland connection. A single private copy
// supplies constant-rate video even when the compositor waits for damage.
pub fn pipe(id: &str, fps: u32) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn stop(_: i32) {
        STOP.store(true, Ordering::Relaxed)
    }
    // GUI launchers may ignore SIGINT. Finish the current raw frame before EOF.
    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }

    let (mut s, c, mut q) = connect()?;
    let h = q.handle();
    let window = s
        .windows
        .iter()
        .find(|(_, v)| !id.is_empty() && v.name == id)
        .ok_or("Window closed. Choose it again.")?
        .0
        .clone();
    s.selected = Some(window.clone());
    let src = s.source.as_ref().unwrap().create_source(&window, &h, ());
    let session =
        s.manager
            .as_ref()
            .unwrap()
            .create_session(&src, manager::Options::empty(), &h, ());
    q.roundtrip(&mut s).map_err(err)?;
    let (w, height) = s.size;
    if !(16..=8192).contains(&w) || !(16..=8192).contains(&height) || w * height > 16_777_216 {
        return Err("Unsupported window size".into());
    }
    let len = w * height * 4;
    let format = s
        .format
        .ok_or("Window does not support RGB shared memory")?;
    // SAFETY: memfd_create returns a new descriptor owned by this helper.
    let fd = unsafe { libc::memfd_create(c"ricapture".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    let file = unsafe { fs::File::from_raw_fd(fd) };
    file.set_len(len as u64).map_err(err)?;
    let pool =
        s.shm
            .as_ref()
            .ok_or("Missing shared memory")?
            .create_pool(file.as_fd(), len, &h, ());
    let buf = pool.create_buffer(0, w, height, w * 4, format, &h, ());
    let mut pixels = vec![0; len as usize];
    let mut out = std::io::stdout().lock();
    let period = Duration::from_secs_f64(1. / fps.clamp(1, 30) as f64);
    let mut next = Instant::now();
    let mut first = true;
    let mut pending = None;
    loop {
        if pending.is_none() {
            let f = session.create_frame(&h, ());
            f.attach_buffer(&buf);
            f.damage_buffer(0, 0, w, height);
            f.capture();
            pending = Some(f);
            q.flush().map_err(err)?;
        }
        while !s.ready {
            if let Some(guard) = q.prepare_read() {
                let mut fd = libc::pollfd {
                    fd: c.as_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let timeout = if first {
                    2000
                } else {
                    next.saturating_duration_since(Instant::now()).as_millis() as i32
                };
                // SAFETY: the connection remains live while polling its descriptor.
                match unsafe { libc::poll(&mut fd, 1, timeout) } {
                    -1 if STOP.load(Ordering::Relaxed) => return Ok(()),
                    -1 => return Err(err(std::io::Error::last_os_error())),
                    0 if first => return Err("Window capture timed out".into()),
                    0 => break,
                    _ => {
                        guard.read().map_err(err)?;
                    }
                }
            }
            q.dispatch_pending(&mut s).map_err(err)?;
            if s.failed || s.size != (w, height) {
                return Err("Window closed, resized or unavailable".into());
            }
        }
        if s.ready {
            pending.take().unwrap().destroy();
            s.ready = false;
            file.read_exact_at(&mut pixels, 0).map_err(err)?;
            if matches!(format, wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888) {
                extern "C" {
                    fn swap_rb(p: *mut u8, len: usize);
                } // SAFETY: pixels holds complete four-byte pixels.
                unsafe { swap_rb(pixels.as_mut_ptr(), pixels.len()) }
            }
        }
        if first {
            out.write_all(&w.to_le_bytes())
                .and_then(|_| out.write_all(&height.to_le_bytes()))
                .map_err(err)?;
            first = false;
            next = Instant::now();
        }
        if STOP.load(Ordering::Relaxed) {
            return Ok(());
        }
        thread::sleep(next.saturating_duration_since(Instant::now()));
        out.write_all(&pixels).map_err(err)?;
        if STOP.load(Ordering::Relaxed) {
            return Ok(());
        }
        next = (next + period).max(Instant::now());
    }
}

pub fn launch_window(id: &str, fps: u32, log: &Path) -> Result<(Child, (i32, i32))> {
    let mut cmd = Command::new(std::env::current_exe().map_err(err)?);
    cmd.args(["--window-pipe", id, &fps.to_string()]);
    let mut child = launch_io(&mut cmd, log, Stdio::null(), Stdio::piped())?;
    let pipe = child.stdout.as_mut().unwrap();
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut b = [0; 8];
    // SAFETY: child stdout is open until the header is read.
    if unsafe { libc::poll(&mut fd, 1, 3500) } <= 0 || pipe.read_exact(&mut b).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Window unavailable. Choose a visible window again.".into());
    }
    Ok((
        child,
        (
            i32::from_le_bytes(b[..4].try_into().unwrap()),
            i32::from_le_bytes(b[4..].try_into().unwrap()),
        ),
    ))
}
