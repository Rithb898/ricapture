mod preview;
mod window;
use preview::{preview_bounds, preview_set, preview_status, Preview};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::Manager;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn read(cmd: &str, args: &[&str]) -> Result<String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if !o.status.success() {
        return Err(format!("{cmd}: {}", String::from_utf8_lossy(&o.stderr)));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().into())
}
#[derive(Serialize, Deserialize)]
struct Screen {
    name: String,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    scale: f64,
    transform: i32,
}
#[derive(Serialize, Deserialize)]
struct Source {
    name: String,
    description: String,
}
#[derive(Serialize)]
struct Devices {
    screens: Vec<Screen>,
    sources: Vec<Source>,
}
fn screens() -> Result<Vec<Screen>> {
    serde_json::from_str(&read("hyprctl", &["monitors", "-j"])?).map_err(err)
}
#[tauri::command]
fn devices() -> Result<Devices> {
    Ok(Devices {
        screens: screens()?,
        sources: serde_json::from_str(&read("pactl", &["-f", "json", "list", "sources"])?)
            .map_err(err)?,
    })
}
#[tauri::command]
async fn select_region(screen: String) -> Result<String> {
    let area = read("slurp", &["-f", "%x,%y %wx%h"]).map_err(|e| {
        if e.trim() == "slurp:" {
            "Selection cancelled".into()
        } else {
            e
        }
    })?;
    let d = devices()?;
    let output = d
        .screens
        .iter()
        .find(|s| s.name == screen)
        .ok_or("Display disconnected")?;
    Ok(geometry(output, &area)?.2)
}
#[derive(Deserialize)]
struct Settings {
    screen: String,
    region: String,
    speaker: String,
    mic: String,
    preset: String,
}
fn geometry(s: &Screen, r: &str) -> Result<(i32, i32, String)> {
    if s.scale != 1. || s.transform != 0 {
        return Err("Choose an unrotated 1× display".into());
    }
    if r.is_empty() {
        return Ok((s.width, s.height, String::new()));
    }
    let v = r
        .split([',', ' ', 'x'])
        .map(str::parse::<i32>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    if let [x, y, w, h] = v[..] {
        if w >= 16
            && h >= 16
            && x >= s.x
            && y >= s.y
            && x as i64 + w as i64 <= s.x as i64 + s.width as i64
            && y as i64 + h as i64 <= s.y as i64 + s.height as i64
        {
            let (w, h) = (w & !1, h & !1);
            return Ok((w, h, format!("{x},{y} {w}x{h}")));
        }
    }
    Err("Draw a region inside the chosen display (at least 16 × 16)".into())
}
fn profile(p: &str, w: i32, h: i32) -> Result<(String, String, String)> {
    let (height, fps, qp) = match p {
        "demo" => (1080, 30, 19),
        "meeting" => (720, 15, 28),
        "ai" => (900, 12, 24),
        _ => return Err("Unknown preset".into()),
    };
    let k = (height as f64 / h as f64)
        .min(height as f64 * 16. / 9. / w as f64)
        .min(1.);
    let even = |n: i32| ((n as f64 * k).round() as i32 & !1).max(16);
    Ok((
        fps.to_string(),
        qp.to_string(),
        format!(
            "hwupload,scale_vaapi=w={}:h={}:format=nv12:out_range=full",
            even(w),
            even(h)
        ),
    ))
}
fn folder() -> Result<PathBuf> {
    let path =
        PathBuf::from(std::env::var_os("HOME").ok_or("Missing HOME")?).join("Videos/RiCapture");
    fs::create_dir_all(&path).map_err(err)?;
    Ok(path)
}
#[tauri::command]
fn open_folder() -> Result<()> {
    let path = folder()?;
    thread::spawn(move || {
        let _ = Command::new("xdg-open").arg(path).status();
    });
    Ok(())
}
#[derive(Default)]
struct State {
    stop: Option<mpsc::Sender<()>>,
    since: Option<Instant>,
    message: String,
}
type Shared = std::sync::Arc<Mutex<State>>;
#[tauri::command]
fn status(state: tauri::State<Shared>) -> (bool, u64, String) {
    let s = state.lock().unwrap();
    (
        s.stop.is_some(),
        s.since.map_or(0, |i| i.elapsed().as_secs()),
        s.message.clone(),
    )
}
#[tauri::command]
fn stop(state: tauri::State<Shared>) {
    if let Some(tx) = &state.lock().unwrap().stop {
        let _ = tx.send(());
    }
}
#[tauri::command]
fn start(settings: Settings, state: tauri::State<Shared>) -> Result<()> {
    let shared = state.inner().clone();
    let mut s = state.lock().unwrap();
    if s.stop.is_some() {
        return Err("Already recording".into());
    }
    let (tx, rx) = mpsc::channel();
    s.stop = Some(tx);
    s.message = "Starting…".into();
    thread::spawn(move || {
        let result = record(settings, rx, &shared);
        let mut s = shared.lock().unwrap();
        s.stop = None;
        s.since = None;
        s.message = match result {
            Ok(name) => format!("Saved {name}"),
            Err(e) => format!("Error · {e}"),
        };
    });
    Ok(())
}
fn tie_to_worker(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Linux ties the child to the spawning worker thread. Only use
    // async-signal-safe operations between fork and exec.
    let parent = std::process::id();
    unsafe {
        c.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() as u32 != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}
fn launch(c: &mut Command, log: &Path) -> Result<Child> {
    launch_io(c, log, Stdio::null(), Stdio::null())
}
fn launch_io(c: &mut Command, log: &Path, input: Stdio, output: Stdio) -> Result<Child> {
    use std::os::unix::process::CommandExt;
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(err)?;
    tie_to_worker(c);
    c.process_group(0)
        .stdin(input)
        .stdout(output)
        .stderr(file)
        .spawn()
        .map_err(|e| format!("{}: {e}", c.get_program().to_string_lossy()))
}
fn finish(children: &mut [Child]) -> bool {
    for c in children.iter_mut() {
        if matches!(c.try_wait(), Ok(None)) {
            unsafe {
                libc::kill(c.id() as i32, libc::SIGINT);
            }
        }
    }
    reap(children)
}
fn reap(children: &mut [Child]) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ok = true;
    for c in children {
        while matches!(c.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(40))
        }
        if matches!(c.try_wait(), Ok(None)) {
            let _ = c.kill();
            ok = false;
        }
        ok &= c.wait().is_ok_and(|s| s.success() || s.code() == Some(255));
    }
    ok
}
fn audio_input(c: &mut Command, format: &str, name: &str) {
    c.args(["-f", format, "-i", name]);
}
fn mix(c: &mut Command, n: usize) {
    if n == 2 {
        c.args(["-filter_complex","[0:a]aresample=async=1000[a];[1:a]aresample=async=1000[b];[a][b]amix=inputs=2:duration=longest"]);
    }
    c.args(["-ac", "2", "-c:a", "aac", "-b:a", "128k"]);
}
fn mux(dir: &Path, audio: bool) -> Result<()> {
    let mut c = Command::new("ffmpeg");
    c.current_dir(dir)
        .args(["-nostdin", "-v", "error", "-i", "video.mkv"]);
    if audio {
        c.args(["-i", "audio.m4a", "-map", "0:v", "-map", "1:a"]);
    }
    c.args(["-c", "copy", "-movflags", "+faststart", "result.mp4"]);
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
    if !tracks.contains("h264") || (audio && !tracks.contains("aac")) {
        return Err("Missing media track".into());
    }
    Ok(())
}
#[derive(Clone, Copy)]
enum Stage {
    Audio,
    Display,
    Encoder,
    Save,
}

fn failure_message(stage: Stage, log: &Path) -> String {
    use std::io::Read;
    let mut data = Vec::new();
    if let Ok(file) = fs::File::open(log) {
        let _ = file.take(16384).read_to_end(&mut data);
    }
    let text = String::from_utf8_lossy(&data);
    let message = if text.contains("No space left on device") {
        "Storage full. Free space in Videos before retrying."
    } else if text.contains("Error parsing options for input file")
        || text.contains("Unrecognized option")
    {
        "FFmpeg rejected recording options. Check the FFmpeg version and update RiCapture."
    } else {
        match stage {
            Stage::Audio => {
                "Audio capture stopped. Refresh audio devices or switch both inputs off and retry."
            }
            Stage::Display => {
                "Wayland capture stopped. Refresh displays and reselect the capture area."
            }
            Stage::Encoder => {
                "Video encoding stopped. Check Intel VA-API access and available disk space."
            }
            Stage::Save => {
                "Recording could not finish. Check available space and the recovery files."
            }
        }
    };
    let folder = log
        .parent()
        .and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy();
    format!("{message} See {folder}/record.log")
}

fn record(p: Settings, rx: mpsc::Receiver<()>, shared: &Shared) -> Result<String> {
    let d = devices()?;
    let screen = d
        .screens
        .iter()
        .find(|s| s.name == p.screen)
        .ok_or("Display disconnected")?;
    let (w, h, region) = geometry(screen, &p.region)?;
    let (fps, qp, filter) = profile(&p.preset, w, h)?;
    let mut audio = Command::new("ffmpeg");
    audio.args(["-nostdin", "-v", "warning"]);
    let mut n = 0;
    for (name, monitor) in [(&p.speaker, true), (&p.mic, false)] {
        if name.is_empty() {
            continue;
        }
        if name.ends_with(".monitor") != monitor || !d.sources.iter().any(|s| s.name == *name) {
            return Err("Audio device unavailable. Refresh devices.".into());
        }
        audio_input(&mut audio, "pulse", name);
        n += 1;
    }
    mix(&mut audio, n);
    let base = folder()?;
    let id = read("date", &["+RiCapture-%Y%m%d-%H%M%S-%N"])?;
    let dir = base.join(format!("{id}.work"));
    fs::create_dir(&dir).map_err(err)?;
    let log = dir.join("record.log");
    let mut video = Command::new("wf-recorder");
    video.args([
        "-o",
        &p.screen,
        "-D",
        "-r",
        &fps,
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
    // This wf-recorder build cannot initialize hwupload. Pipe timestamped
    // frames directly to FFmpeg so it owns the VA-API device and encoder.
    let mut source = launch_io(&mut video, &log, Stdio::null(), Stdio::piped())?;
    let pipe = source.stdout.take().unwrap();
    let mut encoder = Command::new("ffmpeg");
    encoder
        .args([
            "-nostdin",
            "-v",
            "error",
            "-vaapi_device",
            "/dev/dri/renderD128",
            "-f",
            "nut",
            "-i",
            "pipe:0",
            "-vf",
            &filter,
            "-r",
            &fps,
            "-c:v",
            "h264_vaapi",
            "-qp",
            &qp,
            "-bf",
            "0",
        ])
        .arg(dir.join("video.mkv"));
    let mut children = vec![source];
    let mut encoder = match launch_io(&mut encoder, &log, pipe.into(), Stdio::null()) {
        Ok(c) => c,
        Err(e) => {
            finish(&mut children);
            return Err(e);
        }
    };
    if n > 0 {
        match launch(audio.arg(dir.join("audio.m4a")), &log) {
            Ok(c) => children.push(c),
            Err(e) => {
                finish(&mut children);
                reap(std::slice::from_mut(&mut encoder));
                return Err(e);
            }
        }
    }
    {
        let mut s = shared.lock().unwrap();
        s.since = Some(Instant::now());
        s.message = "Recording".into();
    }
    let failure = loop {
        // Identify the first failure before shutdown interrupts sibling processes.
        if children
            .get_mut(1)
            .is_some_and(|audio| !matches!(audio.try_wait(), Ok(None)))
        {
            break Some(Stage::Audio);
        }
        if !matches!(children[0].try_wait(), Ok(None)) {
            break Some(Stage::Display);
        }
        if !matches!(encoder.try_wait(), Ok(None)) {
            break Some(Stage::Encoder);
        }
        if !matches!(
            rx.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break None;
        }
    };
    shared.lock().unwrap().message = "Saving…".into();
    let stopped = finish(&mut children);
    // Let FFmpeg drain the pipe and write its trailer on EOF.
    let encoded = reap(std::slice::from_mut(&mut encoder));
    if let Some(stage) = failure {
        return Err(failure_message(stage, &log));
    }
    if !stopped || !encoded {
        return Err(failure_message(Stage::Save, &log));
    }
    mux(&dir, n > 0).map_err(|e| format!("{e} · {id}.work"))?;
    let name = format!("{id}.mp4");
    fs::hard_link(dir.join("result.mp4"), base.join(&name)).map_err(err)?;
    let _ = fs::remove_dir_all(dir);
    Ok(name)
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 4 && args[1] == "--window-pipe" {
        if let Err(e) = window::pipe(&args[2], args[3].parse().unwrap_or(30)) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return;
    }
    tauri::Builder::default()
        .manage(Shared::default())
        .manage(std::sync::Arc::<Preview>::default())
        .setup(|app| {
            preview::install(
                app.get_webview_window("main").unwrap(),
                app.state::<std::sync::Arc<Preview>>().inner().clone(),
            )?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window.state::<std::sync::Arc<Preview>>().cancel();
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Shared>().lock().unwrap().stop.is_some() {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            preview_set,
            preview_status,
            preview_bounds,
            devices,
            window::windows,
            select_region,
            start,
            stop,
            status,
            open_folder
        ])
        .run(tauri::generate_context!())
        .expect("RiCapture failed");
}

#[cfg(test)]
mod tests;
