# RiCapture

A local desktop recorder for Hyprland and Intel graphics. A small Tauri 2 window controls native processes from Rust. Video stays out of the TypeScript UI. The app has no upload feature.

## Build and launch

Use a Hyprland session with these dependencies available.

- Rust and Cargo, Node.js and pnpm, a C toolchain, pkg-config, GTK 3, libepoxy, GBM, EGL, desktop OpenGL 3.2, WebKitGTK 4.1 and the Tauri 2 Linux development dependencies
- wf-recorder 0.6.0 with Wayland screencopy, rawvideo and NUT output, hyprctl, slurp, GNU date and xdg-open on PATH
- Intel iHD VA-API with H.264 encoding on the first render node (`/dev/dri/renderD128`)
- PipeWire with PulseAudio compatibility, pactl with JSON support, FFmpeg with Pulse input, AAC, VA-API and ffprobe

```sh
pnpm install --frozen-lockfile
pnpm start
```

`pnpm build` creates the standalone development executable at `src-tauri/target/debug/ricapture`. It embeds the UI. Keep the native runtime dependencies on PATH when launching from a key binding. For an optimized build run `pnpm ui && cargo build --release --manifest-path src-tauri/Cargo.toml`.

## Record

1. Choose a display. For a crop, select **Draw region** and drag inside that display. Escape cancels. Use **Full display** to clear the crop.
2. Choose a speaker monitor and a microphone independently. Both default to Off. The refresh arrow reloads all devices. Choices persist locally.
3. Choose a preset and press **Start recording**. The three-second countdown gives you time to move the window off the recorded display. The window itself will appear if left in the capture area.
4. Press **Stop and save** and wait for the filename. Closing is blocked during capture and finalization. **Open folder** opens `~/Videos/RiCapture`.

| Preset | Maximum frame | FPS | H.264 QP |
| --- | --- | ---: | ---: |
| Client demo | 1920 × 1080 | 30 | 19 |
| Meeting | 1280 × 720 | 15 | 28 |
| AI feedback | 1600 × 900 | 12 | 24 |

Smaller regions retain their native size. Crops round down to even dimensions. Only unrotated 1× displays are supported. Regions must be at least 16 × 16 and cannot span displays.

## Live preview

Choose **Show preview** before or during a recording. The image follows the selected display or crop and fits inside the preview without stretching. The preview panel shows the selected display and dimensions while idle. The recording timer stays in the header and the settings scroll separately in small tiles. Use **Hide preview** to stop it independently of recording. Preview starts off each launch. The quality choice persists. High Quality is the default and replaces the former Smooth preference.

| Quality | Maximum image | Target fps |
| --- | --- | ---: |
| High Quality | 1920 × 1080 | 30 |
| Balanced | 1280 × 720 | 30 |
| Economy | 960 × 540 | 15 |

Hover **Live preview** to check the active backend. Neither path opens audio devices. The native GTK OpenGL surface scales RGB frames to fit, retains the previous image during quality changes and clears it on source changes. Preview pauses while picking a region, refreshing devices or when the UI reports it hidden. The window can appear recursively when it overlaps the selected area. Move it outside the crop or onto a second display.

- **DMA-BUF / OpenGL** needs wl_output v4, wlr screencopy v3, Linux DMA-BUF v3 and compatible linear 32-bit RGB on the first render node. For sources fitting 1080p, the compositor fills up to three reusable buffers. EGL imports each frame and the GPU copies it to a private texture before releasing the buffer. This synchronization costs GPU time but avoids CPU pixel copies. After the first image the worker waits for damage. Static displays may show no new frames.
- **wf-recorder / OpenGL** handles larger sources or unsupported DMA-BUF configurations. One persistent process sends raw BGR0 frames through system memory with Lanczos scaling for oversized sources. This costs more CPU and bandwidth. Both paths keep only the newest pending frame and coalesce paint requests.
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

wf-recorder pipes timestamped raw frames through system memory to FFmpeg, which handles Intel VA-API scaling and H.264 encoding. This avoids a hardware upload failure in wf-recorder 0.6.0. Full HD at 30 fps moves about 249 MB/s through the video pipe. Hide preview if recording performance suffers. FFmpeg records the selected Pulse sources separately from video, mixing two inputs into one stereo AAC track. Inputs start independently, so startup offsets and long-session drift are possible. Monitor sources are recognized by the Pulse `.monitor` suffix. A working Pulse server is needed for device discovery even with both inputs off.

Stopping sends SIGINT and allows ten seconds for capture processes to exit. FFmpeg then copies the tracks into a timestamped MP4 and ffprobe checks the streams. Allow space for roughly twice the recording size until this completes. Failed sessions can leave a sibling `.work` directory with a log and partial media. Inspect it before deleting it. A forced shutdown may leave incomplete files. There is no software encoder fallback.

## Verification

Run `pnpm test` on a machine with the Intel render node and FFmpeg described above. Tests use generated frames and sine waves. They check preview selection, quality caps, frame replacement, stale worker rejection, coalesced wakeups, region bounds, scaling, frame rates, MP4 decoding, both frequencies in mixed audio, graceful interruption and worker exit. They never open a desktop capture or audio input. Separate headless Sway testing exercised all three preview modes, switching and hiding preview during recording, and decoding full-display and cropped MP4s. Display metadata and the region picker were simulated, with audio disabled. Physical Hyprland displays, real Pulse routing, synchronization and sustained performance still need live validation.


### Preview paint regression check

Use an isolated headless Wayland session with no physical devices. Put the app on one virtual display and a bright solid test color on a second. Provide matching synthetic monitor metadata to the test build. Sample the center of the **rendered window** at compositor refresh rate, keeping the pointer outside the sample. DOM load counts alone miss blank paints.

1. Enable High Quality, switch to Balanced, Economy and back. After the first frame the sample should retain the source color continuously. The preview bounds should stay fixed.
2. Select a differently colored display. The standby panel may appear until the new frame arrives. The previous color must never reappear. Hide preview and check that the source is gone.
3. Repeat during a silent test recording. Verify the saved video decodes and that the recording button remains accessible at the minimum window size.
