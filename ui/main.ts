declare const __TAURI__: {
  core: { invoke<T>(name: string, args?: object): Promise<T> };
};
const invoke = __TAURI__.core.invoke;
const el = (id: string) => document.getElementById(id)!;
const select = (id: string) => el(id) as HTMLSelectElement;
const btn = (id: string) => el(id) as HTMLButtonElement;
const fields = document.querySelector("fieldset")!,
  note = document.querySelector("p")!,
  timer = document.querySelector("time")!;
const recordButton = btn("record");
const screenInput = select("screen"),
  speaker = select("speaker"),
  mic = select("mic"),
  preset = select("preset");
let area = "",
  counting = false,
  running = false,
  busy = false,
  ready = false;
const system = el("system") as HTMLInputElement,
  windowsInput = select("windows"),
  codec = select("codec"),
  quality = select("quality"),
  bitrate = select("bitrate");
let windowMode = false,
  paused = false;
const selected = () =>
  windowMode ? "window:" + windowsInput.value : screenInput.value;
const settings = () => ({
  screen: selected(),
  speaker: system.checked ? speaker.value : "",
  codec: codec.value,
  quality: quality.value,
  bitrate: bitrate.value,
  mic: mic.value,
  preset: preset.value,
  region: area,
});
function message(text: string, error = false) {
  if (note.textContent !== text) note.textContent = text;
  note.classList.toggle("error", error);
}
function fail(e: unknown) {
  message(String(e), true);
}
function draw() {
  fields.disabled = busy || running || counting;
  const hasWindow = !!windowsInput.value;
  recordButton.disabled =
    busy || ((!ready || (windowMode && !hasWindow)) && !running);
  el("displayRow").hidden = windowMode;
  el("windowRow").hidden = !windowMode;
  speaker.hidden = !system.checked;
  el("outputLabel").hidden = !system.checked;
  el("systemHint").hidden = !windowMode || !system.checked;
  el("bitrateRow").hidden = !system.checked && !mic.value;
  quality.options[0].textContent =
    "Preset · QP " +
    ({ demo: 19, meeting: 28, ai: 24 } as Record<string, number>)[preset.value];
  el("mix").hidden = !running || (!system.checked && !mic.value);
  btn("systemMute").hidden = !system.checked;
  btn("micMute").hidden = !mic.value;
  btn("pause").hidden = !running;
  btn("pause").disabled = busy;
  btn("pause").textContent = paused ? "Resume" : "Pause";
  document.body.classList.toggle("paused", paused && running);
  document.body.classList.toggle("live", running || counting);
  recordButton.textContent = running
    ? "Stop and save"
    : counting
      ? "Cancel countdown"
      : "Start recording";
  for (const id of ["full", "region", "window"]) {
    const active = id === (windowMode ? "window" : area ? "region" : "full");
    btn(id).classList.toggle("active", active);
    btn(id).setAttribute("aria-pressed", String(active));
  }
  btn("region").title = area
    ? "Redraw " + area
    : "Draw a region on the selected display";
  const dimensions = area
    ? area.split(" ")[1].replace("x", " × ")
    : screenInput.selectedOptions[0]?.dataset.size || "";
  el("source").textContent = screenInput.value || "Choose a display";
  el("size").textContent = screenInput.value
    ? (area ? "Region" : "Full display") + " · " + dimensions
    : "";
  el("selection").textContent = screenInput.value + "  " + dimensions;
  if (windowMode) {
    el("source").textContent = hasWindow
      ? windowsInput.selectedOptions[0].text
      : "Choose a window";
    el("size").textContent = "Application window only";
    el("selection").textContent = el("source").textContent;
  }
  el("format").textContent =
    (codec.value === "hevc" ? "HEVC" : "H.264") + " · MP4";
  if (!running && !counting) {
    el("state").textContent = "Ready";
    timer.textContent = "00:00:00";
  }
}
function save() {
  localStorage.setItem(
    "choices",
    JSON.stringify({
      ...settings(),
      screen: screenInput.value,
      windowMode,
      output: speaker.value,
    }),
  );
  draw();
  message("MP4   ·   ~/Videos/RiCapture");
}
type Devices = {
  screens: { name: string; width: number; height: number }[];
  sources: { name: string; description: string }[];
};
async function refresh() {
  pausePreview();
  ready = false;
  busy = true;
  draw();
  try {
    const prev = JSON.parse(localStorage.getItem("choices") || "{}");
    const d = await invoke<Devices>("devices");
    screenInput.replaceChildren(
      ...d.screens.map(({ name, width, height }) => {
        const size = width + " × " + height;
        const option = new Option(name + " · " + size, name);
        option.dataset.size = size;
        return option;
      }),
    );
    let missing = false;
    for (const input of [speaker, mic]) {
      input.replaceChildren(
        input === speaker
          ? new Option("Default output", "default")
          : new Option("Off", ""),
        ...d.sources
          .filter((s) => s.name.endsWith(".monitor") === (input === speaker))
          .map(
            (s) =>
              new Option(s.description.replace(/^Monitor of /, ""), s.name),
          ),
      );
    }
    system.checked = !!prev.speaker;
    if (!prev.speaker && prev.output) prev.speaker = prev.output;
    for (const input of [
      speaker,
      mic,
      screenInput,
      preset,
      codec,
      quality,
      bitrate,
    ]) {
      if (prev[input.id]) {
        if (Array.from(input.options).some((o) => o.value === prev[input.id]))
          input.value = prev[input.id];
        else {
          missing = true;
          if (input === speaker) system.checked = false;
        }
      }
    }
    if (prev.screen && screenInput.value !== prev.screen && !prev.windowMode) {
      screenInput.add(new Option("Choose a display…", ""), 0);
      screenInput.value = "";
    }
    area = prev.screen === screenInput.value ? prev.region || "" : "";
    ready = !!screenInput.value || !!prev.windowMode;
    windowMode = !!prev.windowMode;
    if (windowMode) await loadWindows();
    message(
      !ready
        ? d.screens.length
          ? "Display disconnected. Select a display."
          : "No active displays"
        : missing
          ? "Device disconnected. Check your selections."
          : "MP4   ·   ~/Videos/RiCapture",
      missing || !ready,
    );
  } catch (e) {
    fail(e);
  } finally {
    busy = false;
    draw();
    resumePreview();
  }
}
fields.onchange = (e) => {
  if (e.target === screenInput || e.target === windowsInput) {
    area = "";
    ready = windowMode || !!screenInput.value;
    syncPreview();
  }
  save();
};
btn("refresh").onclick = refresh;
btn("folder").onclick = () => invoke("open_folder").catch(fail);
async function loadWindows() {
  const old = windowsInput.value;
  windowsInput.replaceChildren(new Option("Choose a window…", ""));
  const items = await invoke<Devices["sources"]>("windows");
  for (const { name, description } of items)
    windowsInput.add(new Option(description || "Untitled window", name));
  if (items.some((item) => item.name === old)) windowsInput.value = old;
}
btn("window").onclick = async () => {
  pausePreview();
  windowMode = true;
  ready = true;
  area = "";
  busy = true;
  save();
  try {
    await loadWindows();
  } catch (e) {
    fail(e);
  } finally {
    busy = false;
    draw();
    resumePreview();
  }
};
btn("full").onclick = () => {
  windowMode = false;
  ready = !!screenInput.value;
  area = "";
  syncPreview();
  save();
};
btn("region").onclick = async () => {
  pausePreview();
  busy = true;
  draw();
  try {
    area = await invoke<string>("select_region", { screen: screenInput.value });
    windowMode = false;
    save();
  } catch (e) {
    fail(e);
  } finally {
    busy = false;
    draw();
    resumePreview();
  }
};
for (const id of ["micMute", "systemMute"]) {
  const button = btn(id);
  button.onclick = async () => {
    const muted = button.getAttribute("aria-pressed") !== "true";
    button.disabled = true;
    try {
      await invoke("mute", { mic: id === "micMute", muted });
      button.setAttribute("aria-pressed", String(muted));
      button.textContent =
        (muted ? "Unmute " : "Mute ") + (id === "micMute" ? "mic" : "system");
    } catch (e) {
      fail(e);
    } finally {
      button.disabled = false;
    }
  };
}
btn("pause").onclick = async () => {
  btn("pause").disabled = true;
  try {
    await invoke("pause", { paused: !paused });
  } catch (e) {
    fail(e);
    btn("pause").disabled = false;
  }
};
let interval = 0;
async function poll() {
  try {
    const [active, seconds, label] =
      await invoke<[boolean, number, string]>("status");
    const blocked = active && label !== "Recording" && label !== "Paused";
    const wasPaused = paused;
    paused = label === "Paused";
    const changed = running !== active || busy !== blocked;
    running = active;
    busy = blocked;
    if (changed || !active || wasPaused !== paused) draw();
    if (active) {
      if (el("state").textContent !== label) el("state").textContent = label;
      timer.textContent = [seconds / 3600, (seconds / 60) % 60, seconds % 60]
        .map((n) => String(Math.floor(n)).padStart(2, "0"))
        .join(":");
      message(
        paused
          ? "Paused · Resume or save now."
          : "Stop and save before closing RiCapture.",
      );
      window.setTimeout(poll, 400);
    } else {
      message(label, label.startsWith("Error"));
    }
  } catch (e) {
    fail(e);
    window.setTimeout(poll, 1000);
  }
}
recordButton.onclick = async () => {
  if (running) {
    busy = true;
    draw();
    try {
      await invoke("stop");
    } catch (e) {
      fail(e);
      busy = false;
      draw();
    }
    return;
  }
  if (counting) {
    clearInterval(interval);
    counting = false;
    draw();
    return;
  }
  save();
  for (const id of ["micMute", "systemMute"]) {
    btn(id).setAttribute("aria-pressed", "false");
    btn(id).textContent = id === "micMute" ? "Mute mic" : "Mute system";
  }
  counting = true;
  draw();
  let n = 3;
  el("state").textContent = "Starting in";
  timer.textContent = "3";
  interval = window.setInterval(async () => {
    if (--n) {
      timer.textContent = String(n);
      return;
    }
    clearInterval(interval);
    counting = false;
    busy = true;
    draw();
    try {
      await invoke("start", { settings: settings() });
      await poll();
    } catch (e) {
      busy = false;
      draw();
      fail(e);
    }
  }, 1000);
};
const view = el("view"),
  signal = el("signal"),
  toggle = btn("preview"),
  mode = select("mode");
let enabled = false,
  suspended = false,
  visible = true,
  generation = 0;
const savedQuality = localStorage.getItem("previewMode");
mode.value =
  savedQuality === "balanced" || savedQuality === "economy"
    ? savedQuality
    : "high";
if (savedQuality === "smooth") localStorage.setItem("previewMode", "high");
function pausePreview() {
  suspended = true;
  syncPreview();
}
function resumePreview() {
  suspended = false;
  syncPreview();
}
function positionPreview() {
  const r = view.getBoundingClientRect();
  return invoke("preview_bounds", {
    bounds: {
      x: Math.round(r.left) + 1,
      y: Math.round(r.top) + 1,
      width: Math.round(r.width) - 2,
      height: Math.round(r.height) - 2,
    },
  });
}
new ResizeObserver(() => {
  if (enabled) void positionPreview();
}).observe(view);
window.addEventListener("resize", () => {
  if (enabled) void positionPreview();
});
let paintedSource = "";
function syncPreview() {
  const current = ++generation;
  const active =
    enabled &&
    ready &&
    (!windowMode || !!windowsInput.value) &&
    !document.hidden &&
    !suspended &&
    visible;
  toggle.setAttribute("aria-pressed", String(enabled));
  toggle.classList.toggle("active", enabled);
  toggle.textContent = enabled ? "Hide preview" : "Show preview";
  toggle.disabled = (!ready || (windowMode && !windowsInput.value)) && !enabled;
  const source = selected() + " · " + (area || "Full display");
  if (!active || source !== paintedSource) {
    paintedSource = "";
    view.classList.remove("has-frame");
  }
  signal.className = "";
  signal.title = "";
  signal.textContent = !enabled
    ? "Preview off"
    : active
      ? "Connecting…"
      : "Preview paused";

  const error = (reason: unknown) => {
    if (current !== generation) return;
    enabled = false;
    syncPreview();
    signal.className = "error";
    signal.textContent = String(reason);
  };
  if (active) void positionPreview();
  invoke<number>("preview_set", {
    screen: active ? selected() : "",
    region: area,
    quality: mode.value,
  })
    .then((id) => {
      if (current !== generation || !active) return;
      async function check() {
        if (current !== generation) return;
        try {
          const [session, painted, reason, direct] =
            await invoke<[number, number, string, boolean]>("preview_status");
          if (current !== generation || session !== id) return;
          if (reason) {
            error(reason);
            return;
          }
          if (painted && signal.className !== "connected") {
            paintedSource = source;
            view.classList.add("has-frame");
            signal.className = "connected";
            signal.textContent = "Live preview";
            signal.title =
              source +
              (windowMode
                ? " · Window / OpenGL"
                : direct
                  ? " · DMA-BUF / OpenGL"
                  : " · wf-recorder / OpenGL");
          }
          window.setTimeout(check, painted ? 500 : 100);
        } catch (e) {
          error(e);
        }
      }
      void check();
    })
    .catch((reason) => {
      if (active) error(reason);
    });
}
toggle.onclick = () => {
  enabled = !enabled;
  visible = true;
  syncPreview();
};
mode.onchange = () => {
  localStorage.setItem("previewMode", mode.value);
  syncPreview();
};
document.addEventListener("visibilitychange", syncPreview);
window.addEventListener("pagehide", pausePreview);
window.addEventListener("pageshow", () => {
  if (ready) resumePreview();
});
new IntersectionObserver(([entry]) => {
  if (enabled && visible !== entry.isIntersecting) {
    visible = entry.isIntersecting;
    syncPreview();
  }
}).observe(el("view"));
refresh().then(async () => {
  if ((await invoke<[boolean]>("status"))[0]) poll();
});
