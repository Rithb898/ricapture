# RiCapture

A local desktop recorder for Hyprland and Intel graphics. A Tauri 2 window hosts a React 19 and TypeScript interface built with Vite, Tailwind CSS and shadcn/ui. Rust controls native capture and rendering. Video stays out of React. The app has no upload feature.

## Build and launch

Use a Hyprland session with these dependencies available.

- Rust and Cargo, Node.js 22.12+ and pnpm, a C toolchain, pkg-config, GTK 3, libepoxy, GBM, EGL, desktop OpenGL 3.2, WebKitGTK 4.1 and the Tauri 2 Linux development dependencies
- wf-recorder 0.6.0 with Wayland screencopy, rawvideo and NUT output, hyprctl, slurp, GNU date and xdg-open on PATH
- Intel iHD VA-API with H.264 encoding and optionally HEVC encoding on the first render node (`/dev/dri/renderD128`)
- PipeWire with PulseAudio compatibility, pactl with JSON support, parec, FFmpeg with AAC and VA-API, and ffprobe

```sh
pnpm install --frozen-lockfile
pnpm start
```

`pnpm build` creates the standalone development executable at `src-tauri/target/debug/ricapture`. It embeds the UI. Keep the native runtime dependencies on PATH when launching from a key binding. For an optimized build run `pnpm ui && cargo build --release --manifest-path src-tauri/Cargo.toml`.

## Record

1. Choose **Full display**, **Region** or **Window**. For a region, select a display first, then drag inside it. Escape cancels. In Window mode, search by app ID or title and choose a result. The list refreshes roughly every two seconds while the picker is visible and idle. Closing the selected window clears the choice. Each launch requires a fresh selection.
2. Turn on **Record system audio** for the default output or pick a specific output. The default resolves at recording start. Select a named microphone independently or leave it Off. Both inputs start off on a fresh install. Refresh reloads device choices.
3. Choose a preset and expand **Encoding** for the Intel encoder, quality and audio bitrate. Scroll the settings panel in small tiles. **Start recording** begins a three-second countdown. Move RiCapture outside the capture area for display or region recordings.
4. **Mute system** and **Mute mic** silence only the respective recorded track. The devices stay open while muted. **Pause** closes the current segment and releases recording inputs. **Resume** keeps the mute choices. The timer excludes paused time. An enabled preview remains live while paused.
5. **Stop and save** works while recording or paused. Wait for the filename. Closing is blocked through finalization. **Recordings** opens `~/Videos/RiCapture`.

**Window privacy.** RiCapture uses the compositor's stable foreign toplevel identifier with `ext_foreign_toplevel_list_v1`, `ext_foreign_toplevel_image_capture_source_manager_v1` and `ext_image_copy_capture_manager_v1`. The helper never binds a display output. It cannot fall back to desktop pixels. Window titles and identifiers are excluded from saved preferences. Check preview to distinguish similar titles. A separate dialog, menu or cursor might be absent. System audio includes every app on the selected output.

Only windows advertised by the compositor with a stable capture identifier appear. An app can expose several windows, and a document title may differ from the app ID. If a window is missing, clear the search, open or restore the app’s main window and use the refresh button. Panels, menus and some transient surfaces may be unavailable. The picker never substitutes a display crop.

Keep the selected window mapped and at the same size. Closing or resizing can end capture and trigger recovery. A hidden or minimized window may freeze until the compositor repaints. Unsupported formats or missing protocols produce an error. Window capture needs a compatible 32-bit RGB shared memory format, dimensions of 16–8192 pixels per side and at most 16 megapixels.

### Encoding

H.264 is the compatibility default. HEVC uses Intel hardware and the MP4 `hvc1` tag. It can save space, but playback and browser support vary. Both use constant QP. Leave **Video quality** on Preset for the original settings, or choose 20 for detail, 24 for balance or 28 for smaller files. Lower QP retains more detail. File size varies with motion and content. Stereo AAC offers 96, 128 (default) or 160 kbps. No post-recording video compression pass runs.

| Preset | Maximum frame | FPS | H.264 QP |
| --- | --- | ---: | ---: |
| Client demo | 1920 × 1080 | 30 | 19 |
| Meeting | 1280 × 720 | 15 | 28 |
| AI feedback | 1600 × 900 | 12 | 24 |

Smaller regions retain their native size. Crops round down to even dimensions. For display and region capture, only unrotated 1× displays are supported. Regions must be at least 16 × 16 and cannot span displays.

## Live preview

Choose **Preview** before or during a recording. The image follows the selected display, crop or window and fits inside the preview without stretching. The preview panel shows the selected display and dimensions while idle. The recording timer stays in the header and the settings scroll separately in small tiles. Use **Hide** to stop it independently of recording. Preview starts off each launch. The quality choice persists. High Quality is the default and replaces the former Smooth preference.

| Quality | Maximum image | Target fps |
| --- | --- | ---: |
| High Quality | 1920 × 1080 | 30 |
| Balanced | 1280 × 720 | 30 |
| Economy | 960 × 540 | 15 |

Hover **Live preview** to check the active backend. No preview path opens audio devices. The native GTK OpenGL surface scales RGB frames to fit, retains the previous image during quality changes and clears it on source changes. Preview pauses while picking a region, refreshing devices or when the UI reports it hidden. The window can appear recursively when it overlaps the selected area. Move it outside the crop or onto a second display.

- **DMA-BUF / OpenGL** needs wl_output v4, wlr screencopy v3, Linux DMA-BUF v3 and compatible linear 32-bit RGB on the first render node. For sources fitting 1080p, the compositor fills up to three reusable buffers. EGL imports each frame and the GPU copies it to a private texture before releasing the buffer. This synchronization costs GPU time but avoids CPU pixel copies. After the first image the worker waits for damage. Static displays may show no new frames.
- **wf-recorder / OpenGL** handles larger sources or unsupported DMA-BUF configurations. One persistent process sends raw BGR0 frames through system memory with Lanczos scaling for oversized sources. This costs more CPU and bandwidth. All paths keep only the newest pending frame and coalesce paint requests.
- **Window / OpenGL** uses a separate native window helper and uploads RGB through system memory. Window preview and recording each have their own connection. Expect higher CPU usage than display DMA-BUF, especially at large sizes. The helper repeats the last frame between damage events.
- Recording stays independent. Sharing the existing raw pipe would couple capture startup, scaling, backpressure and shutdown to preview. Preview can stop or switch quality while the encoder keeps running.

### Design references

[OBS Linux PipeWire](https://github.com/obsproject/obs-studio/blob/fb4d98bf/plugins/linux-pipewire/pipewire.c) drains queued buffers in `find_latest_buffer` and imports DMA-BUF textures in `process_video_sync`. RiCapture uses a single pending slot and a raw memory fallback. [wl-screenrec](https://github.com/rosalyntg/wl-screenrec/blob/main/src/main.rs) negotiates format and modifier constraints in `negotiate_format_impl` and maps DRM PRIME frames in `map_drm`. RiCapture uses a narrower linear RGB pool for display and leaves VA-API recording separate.

### Synthetic measurements

Five-second samples on Intel UHD with two isolated headless Sway outputs, a 1080p moving pattern and colored text. CPU covers the application process tree, where 100% is one logical CPU. PSS apportions shared memory. The compositor and pattern generator are excluded. FPS counts preview draws. Text PSNR compares the rendered text area at a 1318-pixel picture width with a Lanczos reference. Higher is closer.

| Mode | FPS | CPU | PSS MiB | Text PSNR dB |
| --- | ---: | ---: | ---: | ---: |
| Previous Smooth | 15.0 | 34.4% | 285 | 18.1 |
| High Quality | 30.0 | 9.2% | 201 | 32.4 |
| Balanced | 30.0 | 9.2% | 202 | 26.6 |
| Economy | 15.0 | 4.7% | 206 | 23.8 |

Per-client DRM counters measured 4.7%, 5.3% and 2.5% render engine activity respectively for the three new modes. With a static source High Quality drew no further frames after warmup, used 0.8% CPU and showed no measurable GPU work. Off used 0.2% CPU. High Quality on the raw fallback measured 66.4% CPU. During a silent Client demo recording, preview delivered 29.0–29.4, 30.0 and 15.0 fps respectively. Total CPU ranged from 83–101% with preview and measured 71% with preview hidden. The FFmpeg video engine counter stayed active at 8.6–9.5%. These short samples depend on the compositor and workload.

## Storage and limitations

Display and region recording pipe timestamped raw frames from wf-recorder to FFmpeg. Window recording pipes raw frames with wall-clock timestamps. Intel VA-API handles scaling and encoding. Full HD at 30 fps moves about 249 MB/s through the video pipe. There is no software encoder fallback.

Each enabled Pulse source runs through parec at 48 kHz. RiCapture applies mute to 20 ms PCM blocks before writing them to the private work directory. Device and pipeline latency still apply. The worker corrects larger clock discrepancies and pads or trims each audio boundary to match the encoded video. Resume starts a fresh video segment. FFmpeg joins the segments by stream copy and encodes a single stereo AAC mix once. This avoids repeated AAC priming delays. The final save can take time on long recordings.

Allow space for approximately twice the video size plus **691 MB per enabled input per hour** of temporary PCM, including muted periods. Successful sessions remove temporary files. A failed session may contain sensitive material in a sibling `.work` folder. Keep it until you verify the output. A source failure triggers an attempt to save completed material and keeps the work folder. An abrupt power loss or full disk can still leave an incomplete last segment.

### Manual recovery

If a save failed, first check for a playable `result.mp4` inside the session's work directory. Preserve a copy before trying repairs. From a **copy** of that directory, the following command joins the completed segments listed in `segments.txt` with both audio inputs. Remove the missing input and replace the filter and its output mapping with `-map 1:a` for one input. With no audio, omit both PCM inputs, the filter and audio options. If the manifest is missing, inspect each `part-N.mkv` with ffprobe and list intact parts in numeric order, one line like `file 'part-0.mkv'` per segment.

```sh
ffmpeg -n -f concat -safe 1 -i segments.txt \
  -f s16le -ar 48000 -ac 2 -i system.pcm \
  -f s16le -ar 48000 -ac 2 -i mic.pcm \
  -filter_complex '[1:a][2:a]amix=inputs=2:duration=longest[m]' \
  -map 0:v -map '[m]' -c:v copy -c:a aac -b:a 128k -shortest -movflags +faststart recovered.mp4
```

## Verification

Run `pnpm test` on a machine with the Intel render node, both hardware encoders and FFmpeg described above. Tests use synthetic video and audio. They check preview bounds and stale frames, region selection, scaling, mixed frequencies, audio timing correction, worker exit and a two-part HEVC join with continuous audio and video packet timestamps. They never open a physical capture device.

Isolated headless Sway testing exercised display, crop and window capture with synthetic monitor metadata and a simulated region picker. A separate PipeWire server supplied 440 Hz and 880 Hz through virtual inputs. Tests checked independent mutes across pause, saving while paused, concurrent preview, H.264 and HEVC decoding, window resize recovery and exclusion of an overlapping window. Actual Hyprland rendering, physical input latency and long-session drift still need live validation.

### Preview paint regression check

Use an isolated headless Wayland session with no physical devices. Put the app on one virtual display and a bright solid test color on a second. Provide matching synthetic monitor metadata to the test build. Sample the center of the **rendered window** at compositor refresh rate, keeping the pointer outside the sample. DOM load counts alone miss blank paints.

1. Enable High Quality, switch to Balanced, Economy and back. After the first frame the sample should retain the source color continuously. The preview bounds should stay fixed.
2. Select a differently colored display. The standby panel may appear until the new frame arrives. The previous color must never reappear. Hide preview and check that the source is gone.
3. Repeat during a silent test recording. Verify the saved video decodes and that the recording button remains accessible at the minimum window size.
