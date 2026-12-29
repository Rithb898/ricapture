use super::*;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
pub(super) enum Control {
    Stop,
    Pause,
    Resume,
}
const RATE: u64 = 48000;
const TRACKS: [&str; 2] = ["system.pcm", "mic.pcm"];

// Only the recorder sees the gate. Never mute the user's sink or microphone.
// Keep one continuous PCM timeline per enabled input, including muted silence.
struct Track {
    child: Child,
    writer: thread::JoinHandle<std::io::Result<u64>>,
}
// Keep short scheduling jitter intact. After an input stall or clock drift,
// put the next packet back on the segment clock instead of shifting speech.
fn align_audio(total: u64, incoming: u64, elapsed: Duration) -> (u64, u64) {
    let expected = (elapsed.as_secs_f64() * RATE as f64) as u64 * 4;
    let end = total + incoming;
    if expected.abs_diff(end) < RATE * 4 / 16 {
        return (0, 0);
    }
    (
        expected.saturating_sub(end),
        end.saturating_sub(expected).min(incoming),
    )
}

fn input(name: &str) -> Command {
    let mut cmd = Command::new("parec");
    cmd.args([
        "--raw",
        "--format=s16le",
        "--rate=48000",
        "--channels=2",
        "--latency-msec=20",
        "--device",
        name,
    ]);
    cmd
}
impl Track {
    fn start(name: &str, index: usize, dir: &Path, shared: &Shared) -> Result<Self> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(TRACKS[index]))
            .map_err(err)?;
        let epoch = Instant::now();
        let mut child = launch_io(
            &mut input(name),
            &dir.join("record.log"),
            Stdio::null(),
            Stdio::piped(),
        )?;
        let mut pipe = child.stdout.take().unwrap();
        let state = shared.clone();
        let writer = thread::spawn(move || {
            let mut buf = [0; 3840];
            let silence = [0; 3840];
            let mut total = 0;
            loop {
                match pipe.read_exact(&mut buf) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(total),
                    Err(e) => return Err(e),
                }
                let (mut pad, skip) = align_audio(total, buf.len() as u64, epoch.elapsed());
                while pad > 0 {
                    let n = pad.min(silence.len() as u64);
                    file.write_all(&silence[..n as usize])?;
                    pad -= n;
                    total += n;
                }
                if state.lock().unwrap().muted[index] {
                    buf.fill(0)
                }
                file.write_all(&buf[skip as usize..])?;
                total += buf.len() as u64 - skip;
            }
        });
        Ok(Self { child, writer })
    }
    fn stop(mut self) -> bool {
        let _ = self.child.kill();
        let _ = self.child.wait();
        matches!(self.writer.join(), Ok(Ok(_)))
    }
}

pub(super) fn assemble(dir: &Path, codec: &str, bitrate: &str) -> Result<()> {
    let mut c = Command::new("ffmpeg");
    c.current_dir(dir).args([
        "-nostdin",
        "-n",
        "-v",
        "error",
        "-f",
        "concat",
        "-safe",
        "1",
        "-i",
        "segments.txt",
    ]);
    let mut n = 0;
    for name in TRACKS {
        if dir.join(name).is_file() {
            c.args(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i", name]);
            n += 1;
        }
    }
    c.args(["-map", "0:v", "-c:v", "copy"]);
    if codec == "hevc" {
        c.args(["-tag:v", "hvc1"]);
    }
    if n == 2 {
        c.args([
            "-filter_complex",
            "[1:a][2:a]amix=inputs=2:duration=longest[m]",
            "-map",
            "[m]",
        ]);
    }
    if n == 1 {
        c.args(["-map", "1:a"]);
    }
    if n > 0 {
        c.args(["-c:a", "aac", "-b:a", bitrate]);
    }
    c.args(["-movflags", "+faststart", "result.mp4"]);
    if !launch(&mut c, &dir.join("record.log"))?
        .wait()
        .map_err(err)?
        .success()
    {
        return Err("MP4 assembly failed".into());
    }
    let tracks = read(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
            dir.join("result.mp4").to_str().ok_or("Invalid path")?,
        ],
    )?;
    if !tracks.contains(codec) || (n > 0 && !tracks.contains("aac")) {
        return Err("Missing media track".into());
    }
    Ok(())
}

fn source(p: &Settings, fps: &str, log: &Path) -> Result<(Child, (i32, i32))> {
    if let Some(id) = p.screen.strip_prefix("window:") {
        return window::launch_window(id, fps.parse().map_err(err)?, log);
    }
    let displays = screens()?;
    let screen = displays
        .iter()
        .find(|s| s.name == p.screen)
        .ok_or("Display disconnected")?;
    let (w, h, region) = geometry(screen, &p.region)?;
    let mut video = Command::new("wf-recorder");
    video.args([
        "-o",
        &p.screen,
        "-D",
        "-r",
        fps,
        "-c",
        "rawvideo",
        "-x",
        "bgr0",
        "-m",
        "nut",
        "-y",
        "-f",
        "/dev/stdout",
    ]);
    if !region.is_empty() {
        video.args(["-g", &region]);
    }
    Ok((
        launch_io(&mut video, log, Stdio::null(), Stdio::piped())?,
        (w, h),
    ))
}

struct Session<'a> {
    p: &'a Settings,
    dir: &'a Path,
    shared: &'a Shared,
    rx: mpsc::Receiver<Control>,
    size: Option<(i32, i32)>,
    duration: Duration,
    count: usize,
}
impl Session<'_> {
    fn segment(&mut self) -> Result<Control> {
        let p = self.p;
        let log = self.dir.join("record.log");
        let (fps, default_qp, _) = profile(&p.preset, 16, 16)?;
        let qp = match p.quality.as_str() {
            "preset" => &default_qp,
            "20" | "24" | "28" => &p.quality,
            _ => return Err("Unknown video quality".into()),
        };
        let window = p.screen.starts_with("window:");
        let (mut src, size) = source(p, &fps, &log)?;
        if self.size.is_some_and(|s| s != size) {
            finish(std::slice::from_mut(&mut src));
            return Err("Source resized. Recording ended.".into());
        }
        self.size = Some(size);
        let (w, h) = size;
        let (_, _, filter) = profile(&p.preset, w, h)?;
        let name = format!("part-{}.mkv", self.count);
        let mut enc = Command::new("ffmpeg");
        enc.args([
            "-nostdin",
            "-v",
            "error",
            "-vaapi_device",
            "/dev/dri/renderD128",
        ]);
        if window {
            enc.args([
                "-f",
                "rawvideo",
                "-use_wallclock_as_timestamps",
                "1",
                "-pixel_format",
                "bgr0",
                "-video_size",
                &format!("{w}x{h}"),
                "-framerate",
                &fps,
            ]);
        } else {
            enc.args(["-f", "nut"]);
        }
        enc.args([
            "-i",
            "pipe:0",
            "-vf",
            &filter,
            "-r",
            &fps,
            "-c:v",
            &format!("{}_vaapi", p.codec),
            "-rc_mode",
            "CQP",
            "-qp",
            qp,
            "-bf",
            "0",
        ])
        .arg(self.dir.join(&name));
        let pipe = src.stdout.take().unwrap();
        let mut encoder = match launch_io(&mut enc, &log, pipe.into(), Stdio::null()) {
            Ok(c) => c,
            Err(e) => {
                finish(std::slice::from_mut(&mut src));
                return Err(e);
            }
        };
        let mut tracks = Vec::new();
        let run = (|| {
            for (i, name) in [&p.speaker, &p.mic].iter().enumerate() {
                if !name.is_empty() {
                    tracks.push(Track::start(name, i, self.dir, self.shared)?);
                }
            }
            {
                let mut s = self.shared.lock().unwrap();
                s.since = Some(Instant::now());
                s.message = "Recording".into();
            }
            loop {
                if tracks
                    .iter_mut()
                    .any(|t| t.writer.is_finished() || !matches!(t.child.try_wait(), Ok(None)))
                {
                    return Err(failure_message(Stage::Audio, &log));
                }
                if !matches!(src.try_wait(), Ok(None)) {
                    return Err(if window {
                        "Window closed, resized or unavailable.".into()
                    } else {
                        failure_message(Stage::Display, &log)
                    });
                }
                if !matches!(encoder.try_wait(), Ok(None)) {
                    return Err(failure_message(Stage::Encoder, &log));
                }
                match self.rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(Control::Resume) | Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Ok(c) => return Ok(c),
                    Err(_) => return Ok(Control::Stop),
                }
            }
        })();
        {
            let mut s = self.shared.lock().unwrap();
            if let Some(t) = s.since.take() {
                s.elapsed += t.elapsed()
            }
            s.message = if matches!(run, Ok(Control::Pause)) {
                "Pausing…"
            } else {
                "Saving…"
            }
            .into();
        }
        let mut sound = true;
        for track in tracks {
            sound &= track.stop();
        }
        let stopped = finish(std::slice::from_mut(&mut src))
            || src.wait().is_ok_and(|s| s.signal() == Some(libc::SIGINT));
        let encoded = reap(std::slice::from_mut(&mut encoder));
        if !sound || !encoded || (!stopped && run.is_ok()) {
            return Err(run
                .err()
                .unwrap_or_else(|| failure_message(Stage::Save, &log)));
        }
        let probe = read(
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
                self.dir.join(&name).to_str().ok_or("Invalid path")?,
            ],
        );
        let Some(seconds) = probe
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|x| x.is_finite() && *x > 0.)
        else {
            return Err(run
                .err()
                .unwrap_or("No frames recorded. Wait for capture to start.".into()));
        };
        // Align every audio boundary to the encoded segment. Short inputs are
        // padded with silence. No AAC encoder delay accumulates across pauses.
        self.duration += Duration::from_secs_f64(seconds);
        self.align_tracks()?;
        let mut list = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("segments.txt"))
            .map_err(err)?;
        writeln!(list, "file '{name}'").map_err(err)?;
        self.count += 1;
        run
    }
    fn align_tracks(&self) -> Result<()> {
        let bytes = (self.duration.as_secs_f64() * RATE as f64).round() as u64 * 4;
        for track in TRACKS {
            let path = self.dir.join(track);
            if path.exists() {
                fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .and_then(|f| f.set_len(bytes))
                    .map_err(err)?;
            }
        }
        Ok(())
    }
    fn capture(&mut self) -> Result<()> {
        while let Control::Pause = self.segment()? {
            {
                let mut s = self.shared.lock().unwrap();
                s.message = "Paused".into();
                s.elapsed = self.duration;
            }
            if !matches!(self.rx.recv(), Ok(Control::Resume)) {
                break;
            }
        }
        Ok(())
    }
}
pub(super) fn record(
    mut p: Settings,
    rx: mpsc::Receiver<Control>,
    shared: &Shared,
) -> Result<String> {
    if !matches!(p.codec.as_str(), "h264" | "hevc")
        || !matches!(p.bitrate.as_str(), "96k" | "128k" | "160k")
    {
        return Err("Invalid encoder settings".into());
    }
    if p.speaker == "default" {
        p.speaker = format!("{}.monitor", read("pactl", &["get-default-sink"])?)
    }
    let devices = devices()?;
    for (name, monitor) in [(&p.speaker, true), (&p.mic, false)] {
        if !name.is_empty()
            && (name.ends_with(".monitor") != monitor
                || !devices.sources.iter().any(|s| s.name == *name))
        {
            return Err("Audio device unavailable. Refresh devices.".into());
        }
    }
    let base = folder()?;
    let id = read("date", &["+RiCapture-%Y%m%d-%H%M%S-%N"])?;
    let dir = base.join(format!("{id}.work"));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(err)?;
    let mut session = Session {
        p: &p,
        dir: &dir,
        shared,
        rx,
        size: None,
        duration: Duration::ZERO,
        count: 0,
    };
    let result = session.capture();
    shared.lock().unwrap().message = "Saving…".into();
    if result.is_err() && session.count > 0 {
        // Drop any uncommitted audio tail from a failed resume.
        session.align_tracks()?;
    }
    if session.count == 0 {
        return Err(format!("{} · {id}.work", result.unwrap_err()));
    }
    let name = format!("{id}.mp4");
    assemble(&dir, &p.codec, &p.bitrate)
        .and_then(|_| fs::hard_link(dir.join("result.mp4"), base.join(&name)).map_err(err))
        .map_err(|e| format!("{e} · {id}.work"))?;
    if let Err(e) = result {
        return Err(format!("{e} Recovered {name} · {id}.work"));
    }
    let _ = fs::remove_dir_all(dir);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_stalls_and_clock_drift_do_not_shift_later_samples() {
        assert_eq!(align_audio(0, 3840, Duration::from_millis(30)), (0, 0));
        assert_eq!(align_audio(0, 3840, Duration::from_secs(1)), (188160, 0));
        assert_eq!(align_audio(220800, 3840, Duration::from_secs(1)), (0, 3840));
    }
    #[test]
    fn audio_capture_is_bound_to_named_input() {
        let cmd = input("synthetic.monitor");
        assert_eq!(cmd.get_args().last().unwrap(), "synthetic.monitor");
        assert_eq!(cmd.get_program(), "parec");
    }
}
