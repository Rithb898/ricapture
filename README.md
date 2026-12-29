# RiCapture

A local desktop recorder for Hyprland and Intel graphics. A small Tauri 2 window controls native processes from Rust. Video stays out of the TypeScript UI. The app has no upload feature.

## Build and launch

Use a Hyprland session with these dependencies available.

- Rust and Cargo, Node.js and pnpm, a C toolchain, pkg-config, GTK 3, WebKitGTK 4.1 and the Tauri 2 Linux development dependencies
- wf-recorder 0.6.0 with Wayland screencopy, hyprctl, slurp, GNU date and xdg-open on PATH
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

## Storage and limitations

wf-recorder copies Wayland frames through system memory and uses Intel hardware for scaling and H.264 encoding. FFmpeg records the selected Pulse sources separately from video, mixing two inputs into one stereo AAC track. Inputs start independently, so startup offsets and long-session drift are possible. Monitor sources are recognized by the Pulse `.monitor` suffix. A working Pulse server is needed for device discovery even with both inputs off.

Stopping sends SIGINT and allows ten seconds for capture processes to exit. FFmpeg then copies the tracks into a timestamped MP4 and ffprobe checks the streams. Allow space for roughly twice the recording size until this completes. Failed sessions can leave a sibling `.work` directory with a log and partial media. Inspect it before deleting it. A forced shutdown may leave incomplete files. There is no software encoder fallback.

## Verification

Run `pnpm test` on a machine with the Intel render node and FFmpeg described above. Tests use generated frames and sine waves. They check region bounds, scaling, frame rates, MP4 decoding, both frequencies in mixed audio, graceful interruption and worker exit. They never open a desktop capture or audio input. Live Wayland capture, Pulse routing, synchronization and sustained performance require separate live validation.
