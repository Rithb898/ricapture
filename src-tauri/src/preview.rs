// WebKit pulls one image at a time. Smooth mode drains MJPEG between requests.
use super::*;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::sync::Arc;

const PERIOD: Duration = Duration::from_millis(167);
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct Target {
    screen: String,
    area: String,
    scale: f64,
    size: (i32, i32),
    layout: (i32, i32, i32, i32),
}
impl Target {
    fn new(screen: &Screen, area: &str) -> Result<Self> {
        let (w, h, area) = geometry(screen, area)?;
        if w <= 0 || h <= 0 {
            return Err("Invalid display size".into());
        }
        Ok(Self {
            size: (w, h),
            screen: screen.name.clone(),
            area,
            scale: (640. / w as f64).min(360. / h as f64).min(1.),
            layout: (screen.x, screen.y, screen.width, screen.height),
        })
    }
    fn smooth(&self) -> Command {
        let even = |n: i32| ((n as f64 * self.scale).round() as i32 & !1).max(2);
        let filter = format!(
            "fps=15,scale={}:{}:flags=fast_bilinear",
            even(self.size.0),
            even(self.size.1)
        );
        let mut cmd = Command::new("wf-recorder");
        cmd.args([
            "-o",
            &self.screen,
            "-D",
            "-c",
            "mjpeg",
            "-F",
            &filter,
            "-x",
            "yuvj420p",
            "-p",
            "threads=1",
            "-m",
            "mjpeg",
            "-y",
            "-f",
            "/dev/stdout",
        ]);
        if !self.area.is_empty() {
            cmd.args(["-g", &self.area]);
        }
        cmd
    }
    fn command(&self) -> Command {
        let mut c = Command::new("grim");
        c.args([
            "-t",
            "jpeg",
            "-q",
            "78",
            "-s",
            &self.scale.to_string(),
            "-c",
        ]);
        if self.area.is_empty() {
            c.args(["-o", &self.screen]);
        } else {
            c.args(["-g", &self.area]);
        }
        c.arg("-");
        c
    }
}

type Reply = tauri::UriSchemeResponder;
fn send(reply: Reply, bytes: Vec<u8>) {
    reply.respond(
        tauri::http::Response::builder()
            .status(if bytes.is_empty() { 503 } else { 200 })
            .header("Content-Type", "image/jpeg")
            .header("Cache-Control", "no-store")
            .body(bytes)
            .unwrap(),
    );
}

#[derive(Default)]
struct Session {
    id: u64,
    requests: Option<mpsc::SyncSender<Reply>>,
    error: String,
}
#[derive(Default)]
pub struct Preview {
    session: Mutex<Session>,
    gate: Mutex<()>,
}
impl Preview {
    pub fn cancel(&self) {
        let mut s = self.session.lock().unwrap();
        s.id += 1;
        s.requests = None;
    }
    fn valid(&self, id: u64) -> bool {
        self.session.lock().unwrap().id == id
    }
}

#[tauri::command]
pub fn preview_set(
    state: tauri::State<Arc<Preview>>,
    screen: String,
    region: String,
    smooth: bool,
) -> Result<u64> {
    state.cancel();
    let mut session = state.session.lock().unwrap();
    session.error.clear();
    let id = session.id;
    if screen.is_empty() {
        return Ok(id);
    }
    let displays = screens()?;
    let output = displays
        .iter()
        .find(|s| s.name == screen)
        .ok_or("Display disconnected")?;
    let target = Target::new(output, &region)?;
    let (tx, rx) = mpsc::sync_channel(1);
    session.requests = Some(tx);
    let preview = state.inner().clone();
    thread::spawn(move || {
        let _guard = preview.gate.lock().unwrap();
        let mut pending = None;
        let result = stream(&target, smooth, &rx, &mut pending, || preview.valid(id));
        {
            let mut s = preview.session.lock().unwrap();
            if s.id == id {
                s.requests = None;
                s.error = result.err().unwrap_or_default();
            }
        }
        for reply in pending.into_iter().chain(rx.try_iter()) {
            send(reply, vec![]);
        }
    });
    Ok(id)
}
#[tauri::command]
pub fn preview_error(state: tauri::State<Arc<Preview>>) -> String {
    state.session.lock().unwrap().error.clone()
}
pub fn respond(state: Arc<Preview>, path: &str, reply: Reply) {
    let id = path.trim_start_matches('/').parse().unwrap_or(0);
    let s = state.session.lock().unwrap();
    if let Some(tx) = s.requests.as_ref().filter(|_| s.id == id) {
        match tx.try_send(reply) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(r) | mpsc::TrySendError::Disconnected(r)) => {
                send(r, vec![])
            }
        }
    } else {
        send(reply, vec![])
    }
}

// A single outstanding image request consumes the next complete JPEG.
// Drain the encoder even when WebKit is slow, discarding unrequested frames.
fn stream(
    target: &Target,
    smooth: bool,
    rx: &mpsc::Receiver<Reply>,
    pending: &mut Option<Reply>,
    valid: impl Fn() -> bool,
) -> Result<()> {
    while valid() {
        *pending = Some(
            rx.recv_timeout(Duration::from_secs(2))
                .map_err(|_| "Preview paused")?,
        );
        let started = Instant::now();
        let mut cmd = if smooth {
            target.smooth()
        } else {
            let displays = screens()?;
            let screen = displays
                .iter()
                .find(|s| s.name == target.screen)
                .ok_or("Display disconnected")?;
            if Target::new(screen, &target.area)?.layout != target.layout {
                return Err("Layout changed. Refresh displays.".into());
            }
            target.command()
        };
        if !valid() {
            break;
        }
        tie_to_worker(&mut cmd);
        let mut child = cmd
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", cmd.get_program().to_string_lossy()))?;
        let last = std::cell::Cell::new(Instant::now());
        let result = read_images(
            child.stdout.take().unwrap(),
            || valid() && last.get().elapsed() < Duration::from_secs(2),
            |bytes| {
                if !valid() {
                    return false;
                }
                if pending.is_none() {
                    *pending = rx.try_recv().ok()
                }
                if let Some(reply) = pending.take() {
                    send(reply, bytes);
                    last.set(Instant::now());
                }
                smooth
            },
        );
        let _ = child.kill();
        let _ = child.wait();
        result?;
        if smooth {
            return Err("Preview paused or timed out".into());
        }
        thread::sleep(PERIOD.saturating_sub(started.elapsed()));
    }
    Ok(())
}

fn read_images(
    mut pipe: std::process::ChildStdout,
    valid: impl Fn() -> bool,
    mut frame: impl FnMut(Vec<u8>) -> bool,
) -> Result<()> {
    let mut buf = [0; 16384];
    let mut bytes = Vec::new();
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    while valid() {
        // The pipe stays open with one reader for the entire poll.
        match unsafe { libc::poll(&mut fd, 1, 20) } {
            -1 => return Err(err(std::io::Error::last_os_error())),
            0 => continue,
            _ => {}
        }
        let n = pipe.read(&mut buf).map_err(err)?;
        if n == 0 {
            return Err("Preview stopped. Check the display or switch modes.".into());
        }
        for &b in &buf[..n] {
            if bytes.len() >= MAX_BYTES {
                return Err("Preview frame too large".into());
            }
            bytes.push(b);
            if bytes.ends_with(&[255, 216]) {
                bytes.clear();
                bytes.extend_from_slice(&[255, 216]);
            }
            if bytes.ends_with(&[255, 217])
                && bytes.starts_with(&[255, 216])
                && !frame(std::mem::take(&mut bytes))
            {
                return Ok(());
            }
        }
    }
    Err("Preview timed out".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(c: Command) -> Vec<String> {
        c.get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }
    #[test]
    fn modes_share_the_normalized_selection() {
        let output = Screen {
            name: "TEST-1".into(),
            width: 1920,
            height: 1080,
            x: -1920,
            y: 0,
            scale: 1.,
            transform: 0,
        };
        let full = Target::new(&output, "").unwrap();
        assert_eq!(full.scale, 1. / 3.);
        assert!(args(full.smooth())
            .iter()
            .any(|a| a.contains("fps=15,scale=640:360")));
        assert!(args(full.command())
            .windows(2)
            .any(|a| a == ["-o", "TEST-1"]));
        let crop = Target::new(&output, "-1800,50 801x601").unwrap();
        for cmd in [crop.smooth(), crop.command()] {
            let opts = args(cmd);
            assert!(opts.windows(2).any(|a| a == ["-g", "-1800,50 800x600"]));
            assert!(!opts.iter().any(|a| a == "-a" || a.contains("audio")));
        }
        assert!(args(crop.smooth())
            .iter()
            .any(|a| a.contains("scale=480:360")));
    }
    #[test]
    fn parse_multiple_frames_across_pipe_reads() {
        use std::io::Write;
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let writer = thread::spawn(move || {
            input.write_all(&[0, 255, 216]).unwrap();
            input.write_all(&[7; 42000]).unwrap();
            input.write_all(&[255, 217, 255, 216, 9, 255, 217]).unwrap();
        });
        let mut frames = vec![];
        read_images(
            child.stdout.take().unwrap(),
            || true,
            |bytes| {
                frames.push(bytes);
                frames.len() < 2
            },
        )
        .unwrap();
        writer.join().unwrap();
        child.wait().unwrap();
        assert_eq!(frames[0].len(), 42004);
        assert_eq!(frames[1], [255, 216, 9, 255, 217]);
    }
    #[test]
    fn reject_oversized_and_truncated_streams() {
        for n in [8, MAX_BYTES + 1] {
            let mut child = Command::new("head")
                .args(["-c", &n.to_string(), "/dev/zero"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let result = read_images(
                child.stdout.take().unwrap(),
                || true,
                |_| panic!("invalid frame"),
            );
            assert!(result.is_err());
            child.wait().unwrap();
        }
    }
}
