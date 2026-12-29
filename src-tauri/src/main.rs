mod preview;
mod recording;
use recording::{record, Control};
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
    quality: String,
    codec: String,
    bitrate: String,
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
    stop: Option<mpsc::Sender<Control>>,
    elapsed: Duration,
    muted: [bool; 2],
    since: Option<Instant>,
    message: String,
}
type Shared = std::sync::Arc<Mutex<State>>;
#[tauri::command]
fn status(state: tauri::State<Shared>) -> (bool, u64, String) {
    let s = state.lock().unwrap();
    (
        s.stop.is_some(),
        (s.elapsed + s.since.map_or(Duration::ZERO, |i| i.elapsed())).as_secs(),
        s.message.clone(),
    )
}
#[tauri::command]
fn stop(state: tauri::State<Shared>) {
    if let Some(tx) = &state.lock().unwrap().stop {
        let _ = tx.send(Control::Stop);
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
    s.elapsed = Duration::ZERO;
    s.muted = [false; 2];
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
            libc::signal(libc::SIGINT, libc::SIG_DFL);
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

#[tauri::command]
fn pause(state: tauri::State<Shared>, paused: bool) -> Result<()> {
    let mut s = state.lock().unwrap();
    if s.message != if paused { "Recording" } else { "Paused" } {
        return Err("Recording state changed".into());
    }
    s.stop
        .as_ref()
        .ok_or("Recording ended")?
        .send(if paused {
            Control::Pause
        } else {
            Control::Resume
        })
        .map_err(err)?;
    s.message = if paused { "Pausing…" } else { "Resuming…" }.into();
    Ok(())
}
#[tauri::command]
fn mute(state: tauri::State<Shared>, mic: bool, muted: bool) -> Result<()> {
    let mut s = state.lock().unwrap();
    if s.stop.is_none() {
        return Err("Recording ended".into());
    }
    s.muted[mic as usize] = muted;
    Ok(())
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
            pause,
            mute,
            status,
            open_folder
        ])
        .run(tauri::generate_context!())
        .expect("RiCapture failed");
}

#[cfg(test)]
mod tests;
