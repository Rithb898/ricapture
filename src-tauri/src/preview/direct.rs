// A separate Wayland connection keeps screencopy errors away from GTK and
// the recording process. Only the selected wl_output is ever requested.
use super::*;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use wayland_client::{
    delegate_noop,
    protocol::{wl_buffer, wl_output, wl_registry},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dma,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as capture, zwlr_screencopy_manager_v1 as manager,
};

pub(super) struct Buffer {
    pub fd: OwnedFd,
    pub stride: u32,
    pub format: u32,
}
extern "C" {
    fn preview_allocate(w: i32, h: i32, format: u32, stride: *mut u32) -> i32;
}

#[derive(Default)]
struct Client {
    outputs: Vec<(String, wl_output::WlOutput)>,
    manager: Option<manager::ZwlrScreencopyManagerV1>,
    dma: Option<dma::ZwpLinuxDmabufV1>,
    format: Option<(u32, u32, u32)>,
    offered: bool,
    ready: bool,
    failed: bool,
}
impl Dispatch<wl_registry::WlRegistry, ()> for Client {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
        {
            match interface.as_str() {
                "wl_output" if version >= 4 => {
                    registry.bind::<wl_output::WlOutput, _, _>(name, 4, q, ());
                }
                "zwlr_screencopy_manager_v1" if version >= 3 => {
                    s.manager = Some(registry.bind(name, 3, q, ()))
                }
                "zwp_linux_dmabuf_v1" if version >= 3 => {
                    s.dma = Some(registry.bind(name, 3, q, ()))
                }
                _ => {}
            }
        }
    }
}
impl Dispatch<wl_output::WlOutput, ()> for Client {
    fn event(
        s: &mut Self,
        out: &wl_output::WlOutput,
        e: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = e {
            s.outputs.push((name, out.clone()))
        }
    }
}
impl Dispatch<capture::ZwlrScreencopyFrameV1, ()> for Client {
    fn event(
        s: &mut Self,
        _: &capture::ZwlrScreencopyFrameV1,
        e: capture::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            capture::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => s.format = Some((format, width, height)),
            capture::Event::BufferDone => s.offered = true,
            capture::Event::Flags { flags } if u32::from(flags) != 0 => s.failed = true,
            capture::Event::Ready { .. } => s.ready = true,
            capture::Event::Failed => s.failed = true,
            _ => {}
        }
    }
}
delegate_noop!(Client:ignore manager::ZwlrScreencopyManagerV1);
delegate_noop!(Client:ignore dma::ZwpLinuxDmabufV1);
delegate_noop!(Client:ignore params::ZwpLinuxBufferParamsV1);
delegate_noop!(Client:ignore wl_buffer::WlBuffer);

fn allocate(
    dma: &dma::ZwpLinuxDmabufV1,
    q: &QueueHandle<Client>,
    format: u32,
    (w, h): (i32, i32),
) -> Result<(Arc<Buffer>, wl_buffer::WlBuffer)> {
    let mut stride = 0;
    // The allocator only exports a single-plane, linear RGB buffer.
    let fd = unsafe { preview_allocate(w, h, format, &mut stride) };
    if fd < 0 {
        return Err("No compatible linear DMA-BUF".into());
    }
    // The exported descriptor is owned by this frame pool.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let parameters = dma.create_params(q, ());
    parameters.add(fd.as_fd(), 0, 0, stride, 0, 0);
    let wl = parameters.create_immed(w, h, format, params::Flags::empty(), q, ());
    parameters.destroy();
    Ok((Arc::new(Buffer { fd, stride, format }), wl))
}

pub(super) fn run(target: &Target, quality: Quality, preview: &Preview, id: u64) -> Result<()> {
    if target.size != target.dimensions(Quality::High) {
        return Err("Oversized source".into());
    }
    let conn = Connection::connect_to_env().map_err(err)?;
    let mut queue = conn.new_event_queue();
    let q = queue.handle();
    conn.display().get_registry(&q, ());
    let mut s = Client::default();
    queue.roundtrip(&mut s).map_err(err)?;
    queue.roundtrip(&mut s).map_err(err)?;
    let manager = s.manager.take().ok_or("No screencopy v3")?;
    let dma = s.dma.take().ok_or("No Linux DMA-BUF")?;
    let (_, out) = s
        .outputs
        .iter()
        .find(|(name, _)| *name == target.screen)
        .cloned()
        .ok_or("Output unavailable")?;
    let (w, h) = target.size;
    let mut pool: Vec<(Arc<Buffer>, wl_buffer::WlBuffer)> = Vec::new();
    let period = Duration::from_secs_f64(1. / quality.profile().2 as f64);
    let mut next = Instant::now();
    let mut first = true;
    while preview.valid(id) {
        thread::sleep(next.saturating_duration_since(Instant::now()));
        next = next.max(Instant::now() - period) + period;
        if !preview.valid(id) {
            return Ok(());
        }
        let frame = if let Some((x, y)) = target.offset {
            manager.capture_output_region(1, &out, x, y, w, h, &q, ())
        } else {
            manager.capture_output(1, &out, &q, ())
        };
        s.format = None;
        s.ready = false;
        s.offered = false;
        let mut current = None;
        let started = Instant::now();
        while !s.ready {
            if !preview.valid(id) {
                return Ok(());
            }
            if preview.session.lock().unwrap().import_failed {
                return Err("EGL import failed".into());
            }
            if s.failed || ((first || !s.offered) && started.elapsed() > Duration::from_secs(2)) {
                return Err("Screencopy failed".into());
            }
            if s.offered && current.is_none() {
                let (format, width, height) = s.format.ok_or("Missing DMA-BUF offer")?;
                if (width, height) != (w as u32, h as u32)
                    || pool.first().is_some_and(|(b, _)| b.format != format)
                {
                    return Err("Output format changed".into());
                }
                // A buffer is writable only when neither GTK nor the pending
                // frame slot holds it. The third buffer absorbs a slow paint.
                let index = match pool.iter().position(|(b, _)| Arc::strong_count(b) == 1) {
                    Some(i) => i,
                    None if pool.len() < 3 => {
                        pool.push(allocate(&dma, &q, format, (w, h))?);
                        pool.len() - 1
                    }
                    _ => return Err("Buffer pool exhausted".into()),
                };
                let (b, wl) = &pool[index];
                if first {
                    frame.copy(wl)
                } else {
                    frame.copy_with_damage(wl)
                }
                current = Some(b.clone());
            }
            queue.flush().map_err(err)?;
            if let Some(guard) = queue.prepare_read() {
                let mut fd = libc::pollfd {
                    fd: conn.as_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // Only this worker owns the connection and reads this socket.
                match unsafe { libc::poll(&mut fd, 1, 50) } {
                    -1 => return Err(err(std::io::Error::last_os_error())),
                    0 => continue,
                    _ => {
                        guard.read().map_err(err)?;
                    }
                }
            }
            queue.dispatch_pending(&mut s).map_err(err)?;
        }
        frame.destroy();
        if s.failed {
            return Err("Unsupported transform".into());
        }
        if current.is_none() {
            return Err("Missing frame buffer".into());
        }
        let picture = Frame {
            id,
            size: (w, h),
            output: target.dimensions(quality),
            dma: current,
            pixels: vec![],
        };
        if preview.session.lock().unwrap().publish(picture).is_none() {
            break;
        }
        preview.notify();
        first = false;
    }
    Ok(())
}
