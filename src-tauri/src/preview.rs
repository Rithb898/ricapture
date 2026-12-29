// WebKit pulls one image at a time. Drain MJPEG even when WebKit is busy.
use super::*;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::sync::Arc;

// Enough for a detailed 1080p JPEG, with a hard ceiling on malformed streams.
const MAX_BYTES: usize = 8 * 1024 * 1024;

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
        let (w, h) = self.dimensions(quality);
        let (_, _, fps) = quality.profile();
        let filter = format!("fps={fps},scale={w}:{h}:flags=lanczos");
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
            "yuvj444p",
            "-p",
            "threads=2",
            "-p",
            "qmin=2",
            "-p",
            "qmax=2",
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
    quality: Quality,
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
        let result = stream(&target, quality, &rx, &mut pending, || preview.valid(id));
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
    quality: Quality,
    rx: &mpsc::Receiver<Reply>,
    pending: &mut Option<Reply>,
    valid: impl Fn() -> bool,
) -> Result<()> {
    *pending = Some(
        rx.recv_timeout(Duration::from_secs(3))
            .map_err(|_| "Preview paused")?,
    );
    let mut cmd = target.command(quality);
    if !valid() {
        return Ok(());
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
            true
        },
    );
    let _ = child.kill();
    let _ = child.wait();
    result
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
        // Search only the new bytes and the previous trailing byte, including
        // split markers. Avoid scanning every pixel byte in a Rust debug loop.
        let mut start = bytes.len().saturating_sub(1);
        bytes.extend_from_slice(&buf[..n]);
        while let Some(offset) = memchr::memmem::find(&bytes[start..], &[255, 217]) {
            let end = start + offset + 2;
            if end > MAX_BYTES {
                return Err("Preview frame too large".into());
            }
            let tail = bytes.split_off(end);
            let mut jpeg = std::mem::replace(&mut bytes, tail);
            if let Some(begin) = memchr::memmem::find(&jpeg, &[255, 216]) {
                jpeg.drain(..begin);
                if !frame(jpeg) {
                    return Ok(());
                }
            }
            start = 0;
        }
        if bytes.len() > MAX_BYTES {
            return Err("Preview frame too large".into());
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
        let crop = Target::new(&output, "-1800,50 801x601").unwrap();
        for q in [Quality::High, Quality::Balanced, Quality::Economy] {
            let (w, h, fps) = q.profile();
            assert_eq!(full.dimensions(q), (w, h));
            let args_full = args(full.command(q));
            assert!(args_full
                .iter()
                .any(|a| a.contains(&format!("fps={fps},scale={w}:{h}"))));
            assert!(args_full.windows(2).any(|a| a == ["-o", "TEST-1"]));
            let opts = args(crop.command(q));
            assert!(opts.windows(2).any(|a| a == ["-g", "-1800,50 800x600"]));
            assert!(!opts.iter().any(|a| a == "-a" || a.contains("audio")));
        }
        assert_eq!(crop.dimensions(Quality::High), (800, 600));
        assert_eq!(crop.dimensions(Quality::Economy), (720, 540));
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
