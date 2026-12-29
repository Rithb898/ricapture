use super::*;

#[test]
fn bounds_and_even_crop() {
    let screen = Screen {
        name: "test".into(),
        width: 1920,
        height: 1080,
        x: -1920,
        y: 0,
        scale: 1.,
        transform: 0,
    };
    assert_eq!(
        geometry(&screen, "-1800,5 801x599").unwrap(),
        (800, 598, "-1800,5 800x598".into())
    );
    for r in [
        "-20,0 50x50",
        "-2000,0 100x100",
        "-1920,0 5x6",
        "bogus",
        "-100,0 2147483647x64",
    ] {
        assert!(geometry(&screen, r).is_err())
    }
}
#[test]
fn small_regions_keep_native_size() {
    assert!(profile("demo", 800, 600).unwrap().2.contains("w=800:h=600"));
    assert!(profile("other", 800, 600).is_err())
}
#[test]
fn synthetic_media() {
    let root = std::env::temp_dir().join(format!("ricapture-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for (preset, n, size) in [
        ("demo", 0, "1920x1080"),
        ("meeting", 1, "1280x720"),
        ("ai", 2, "1600x900"),
    ] {
        let dir = root.join(preset);
        fs::create_dir(&dir).unwrap();
        let (fps, qp, filter) = profile(preset, 1920, 1080).unwrap();
        let run = |c: &mut Command| assert!(c.current_dir(&dir).status().unwrap().success());
        run(Command::new("ffmpeg").args([
            "-v",
            "error",
            "-vaapi_device",
            "/dev/dri/renderD128",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=size=1920x1080:rate={fps},format=bgr0"),
            "-t",
            "1",
            "-vf",
            &filter,
            "-c:v",
            "h264_vaapi",
            "-qp",
            &qp,
            "video.mkv",
        ]));
        fs::write(dir.join("segments.txt"), "file 'video.mkv'\n").unwrap();
        for (freq, name) in [(440, "system.pcm"), (880, "mic.pcm")].iter().take(n) {
            run(Command::new("ffmpeg").args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration=1"),
                "-ac",
                "2",
                "-ar",
                "48000",
                "-f",
                "s16le",
                name,
            ]));
        }
        recording::assemble(&dir, "h264", "128k").unwrap();
        let file = dir.join("result.mp4");
        let probe = read(
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,width,height,r_frame_rate",
                "-of",
                "json",
                file.to_str().unwrap(),
            ],
        )
        .unwrap();
        let streams = serde_json::from_str::<serde_json::Value>(&probe).unwrap()["streams"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(streams.len(), if n == 0 { 1 } else { 2 });
        assert_eq!(
            format!("{}x{}", streams[0]["width"], streams[0]["height"]),
            size
        );
        assert_eq!(streams[0]["r_frame_rate"], format!("{fps}/1"));
        run(Command::new("ffmpeg").args([
            "-v",
            "error",
            "-xerror",
            "-i",
            "result.mp4",
            "-f",
            "null",
            "-",
        ]));
        if n == 2 {
            let data = Command::new("ffmpeg")
                .current_dir(&dir)
                .args([
                    "-v",
                    "error",
                    "-i",
                    "result.mp4",
                    "-ac",
                    "1",
                    "-ar",
                    "8000",
                    "-f",
                    "f32le",
                    "-",
                ])
                .output()
                .unwrap()
                .stdout;
            for freq in [440., 880.] {
                let power: f32 = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        f32::from_le_bytes(*b)
                            * (std::f32::consts::TAU * freq * i as f32 / 8000.).sin()
                    })
                    .sum();
                assert!(power.abs() > 40., "missing {freq} Hz");
            }
        }
    }
    fs::remove_dir_all(root).unwrap()
}
#[test]
fn interrupt_and_reap() {
    let dir = std::env::temp_dir().join(format!("ricapture-stop-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut c = launch(
        Command::new("ffmpeg")
            .current_dir(&dir)
            .args(["-v", "error", "-re", "-f", "lavfi", "-i", "sine", "out.m4a"]),
        &dir.join("log"),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(900));
    assert!(finish(std::slice::from_mut(&mut c)));
    assert!(c.try_wait().unwrap().is_some());
    assert!(Command::new("ffprobe")
        .current_dir(&dir)
        .args(["-v", "error", "out.m4a"])
        .status()
        .unwrap()
        .success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn worker_exit_interrupts_child() {
    use std::os::unix::process::ExitStatusExt;
    let mut child =
        thread::spawn(|| launch(Command::new("sleep").arg("3"), Path::new("/dev/null")).unwrap())
            .join()
            .unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGINT));
}

#[test]
fn error_prioritizes_bad_options_over_cascading_pipe_failure() {
    let dir = std::env::temp_dir().join(format!("ricapture-errors-{}.work", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let log = dir.join("record.log");
    fs::write(
        &log,
        "Error parsing options for input file test_mic.\nError opening input file pipe:0.",
    )
    .unwrap();
    let msg = failure_message(Stage::Encoder, &log);
    assert!(msg.contains("FFmpeg rejected") && msg.contains(".work/record.log"));
    assert!(!msg.contains("test_mic"));
    fs::write(&log, "Connection refused").unwrap();
    assert!(failure_message(Stage::Audio, &log).contains("Refresh audio devices"));
    fs::write(&log, "No space left on device").unwrap();
    assert!(failure_message(Stage::Audio, &log).contains("Storage full"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn joined_video_has_one_audio_timeline_and_no_pause_gap() {
    let dir = std::env::temp_dir().join(format!("ricapture-join-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (i, color) in ["red", "blue"].iter().enumerate() {
        let status = Command::new("ffmpeg")
            .current_dir(&dir)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("color={color}:s=320x240:r=30:d=1,format=nv12"),
                "-vaapi_device",
                "/dev/dri/renderD128",
                "-vf",
                "hwupload",
                "-c:v",
                "hevc_vaapi",
                "-bf",
                "0",
                "-qp",
                "24",
                &format!("part-{i}.mkv"),
            ])
            .status()
            .unwrap();
        assert!(status.success());
    }
    fs::write(
        dir.join("segments.txt"),
        "file 'part-0.mkv'\nfile 'part-1.mkv'\n",
    )
    .unwrap();
    fs::write(dir.join("mic.pcm"), vec![0u8; 48000 * 4 * 2]).unwrap();
    recording::assemble(&dir, "hevc", "96k").unwrap();
    let file = dir.join("result.mp4");
    let probe = read(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "packet=stream_index,pts_time:stream=codec_tag_string,duration",
            "-of",
            "json",
            file.to_str().unwrap(),
        ],
    )
    .unwrap();
    let data: serde_json::Value = serde_json::from_str(&probe).unwrap();
    assert_eq!(data["streams"][0]["codec_tag_string"], "hvc1");
    for (index, interval) in [1. / 30., 1024. / 48000.].iter().enumerate() {
        let pts: Vec<f64> = data["packets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["stream_index"] == index)
            .map(|p| p["pts_time"].as_str().unwrap().parse().unwrap())
            .collect();
        assert!(pts.len() >= 60);
        assert!(pts
            .windows(2)
            .all(|w| (w[1] - w[0] - interval).abs() < 0.002));
        let duration: f64 = data["streams"][index]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((duration - 2.).abs() < 0.01);
    }
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(file)
        .args(["-f", "null", "-"])
        .status()
        .unwrap()
        .success());
    fs::remove_dir_all(dir).unwrap();
}
