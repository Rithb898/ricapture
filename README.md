# RiCapture

A local desktop recorder for Hyprland and Intel graphics. A small Tauri 2 window controls native processes from Rust. Video stays out of the TypeScript UI. The app has no upload feature.

## Build and launch

Use a Hyprland session with these dependencies available.

- Rust and Cargo, Node.js and pnpm, a C toolchain, pkg-config, GTK 3, WebKitGTK 4.1 and the Tauri 2 Linux development dependencies
- wf-recorder 0.6.0 with Wayland screencopy, rawvideo/NUT and MJPEG output, hyprctl, slurp, GNU date and xdg-open on PATH
- grim with JPEG support for Economy preview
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

Choose **Show preview** before or during a recording. The image follows the selected display or crop and fits inside the preview without stretching. The preview panel shows the selected display and dimensions while idle. The recording timer stays in the header and the settings scroll separately in small tiles. Use **Hide preview** to stop it independently of recording. The speed choice persists. Preview starts off each launch.

- **Smooth** uses one persistent wf-recorder process and targets 15 fps. CPU scaling and JPEG encoding add load alongside recording.
- **Economy** requests individual scaled JPEGs from grim at up to 6 fps. Actual speed depends on display size, compositor load and process startup time.
- Both modes cap the image at 640 × 360. Neither opens audio inputs. Rust delivers JPEGs to WebKit over an in-memory image protocol with caching disabled. WebKit decodes one image at a time and draws it onto a persistent canvas. A speed change keeps the last frame visible until the next one is ready. Changing the source immediately clears the previous image. Unrequested MJPEG frames are discarded, and frames over 1 MiB are rejected.
- Preview pauses while drawing a region, refreshing devices or when WebKit reports the page or preview hidden. A two-second timeout stops a stalled stream. If the compositor suspends drawing without a visibility event, toggle preview back on to reconnect.
- Preview shows the selected source before preset scaling. It can include the RiCapture window recursively. Keep the window outside the capture area to avoid this. Use Tab to focus controls and Space to activate buttons. Button movement is disabled when the webview reports reduced motion.

## Storage and limitations

wf-recorder pipes timestamped raw frames through system memory to FFmpeg, which handles Intel VA-API scaling and H.264 encoding. This avoids a hardware upload failure in wf-recorder 0.6.0. Full HD at 30 fps moves about 249 MB/s through the video pipe. Hide preview if recording performance suffers. FFmpeg records the selected Pulse sources separately from video, mixing two inputs into one stereo AAC track. Inputs start independently, so startup offsets and long-session drift are possible. Monitor sources are recognized by the Pulse `.monitor` suffix. A working Pulse server is needed for device discovery even with both inputs off.

Stopping sends SIGINT and allows ten seconds for capture processes to exit. FFmpeg then copies the tracks into a timestamped MP4 and ffprobe checks the streams. Allow space for roughly twice the recording size until this completes. Failed sessions can leave a sibling `.work` directory with a log and partial media. Inspect it before deleting it. A forced shutdown may leave incomplete files. There is no software encoder fallback.

## Verification

Run `pnpm test` on a machine with the Intel render node and FFmpeg described above. Tests use generated frames and sine waves. They check preview selection, MJPEG framing, oversized and incomplete images, region bounds, scaling, frame rates, MP4 decoding, both frequencies in mixed audio, graceful interruption and worker exit. They never open a desktop capture or audio input. Separate headless Sway testing exercised both preview modes, switching and hiding preview during recording, and decoding full-display and cropped MP4s. Display metadata and the region picker were simulated, with audio disabled. Physical Hyprland displays, real Pulse routing, synchronization and sustained performance still need live validation.


### Preview paint regression check

Use an isolated headless Wayland session with no physical devices. Put the app on one virtual display and a bright solid test color on a second. Provide matching synthetic monitor metadata to the test build. Sample the center of the **rendered window** at compositor refresh rate, keeping the pointer outside the sample. DOM load counts alone miss blank paints.

1. Enable Smooth, switch to Economy and back. After the first frame the sample should retain the source color continuously. The preview bounds should stay fixed.
2. Select a differently colored display. The standby panel may appear until decoding completes. The previous color must never reappear. Hide preview and check that the source is gone.
3. Repeat during a silent test recording. Verify the saved video decodes and that the recording button remains accessible at the minimum window size.
