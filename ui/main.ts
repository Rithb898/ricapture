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
const settings = () => ({
  screen: screenInput.value,
  speaker: speaker.value,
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
  recordButton.disabled = busy || (!ready && !running);
  document.body.classList.toggle("live", running || counting);
  recordButton.textContent = running
    ? "Stop and save"
    : counting
      ? "Cancel countdown"
      : "Start recording";
  btn("region").textContent = area ? "Redraw region" : "Draw region";
  btn("region").title = area
    ? "Selected region: " + area
    : "Draw a region on the selected display";
  btn("region").classList.toggle("active", !!area);
  btn("full").classList.toggle("active", !area);
  btn("full").setAttribute("aria-pressed", String(!area));
  btn("region").setAttribute("aria-pressed", String(!!area));
  const dimensions = area
    ? area.split(" ")[1].replace("x", " × ")
    : screenInput.selectedOptions[0]?.dataset.size || "";
  el("source").textContent = screenInput.value || "Choose a display";
  el("size").textContent = screenInput.value
    ? (area ? "Region" : "Full display") + " · " + dimensions
    : "";
  el("selection").textContent = screenInput.value + "  " + dimensions;
  el("format").textContent = "H.264 · MP4";
  if (!running && !counting) {
    el("state").textContent = "Ready";
    timer.textContent = "00:00:00";
  }
}
function save() {
  localStorage.setItem("choices", JSON.stringify(settings()));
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
        new Option("Off", ""),
        ...d.sources
          .filter((s) => s.name.endsWith(".monitor") === (input === speaker))
          .map(
            (s) =>
              new Option(s.description.replace(/^Monitor of /, ""), s.name),
          ),
      );
    }
    for (const input of [speaker, mic, screenInput, preset]) {
      if (prev[input.id]) {
        if (Array.from(input.options).some((o) => o.value === prev[input.id]))
          input.value = prev[input.id];
        else missing = true;
      }
    }
    area = prev.screen === screenInput.value ? prev.region || "" : "";
    ready = !!screenInput.value;
    message(
      !ready
        ? "No active displays"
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
  if (e.target === screenInput) {
    area = "";
    syncPreview();
  }
  save();
};
btn("refresh").onclick = refresh;
btn("folder").onclick = () => invoke("open_folder").catch(fail);
btn("full").onclick = () => {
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
    save();
  } catch (e) {
    fail(e);
  } finally {
    busy = false;
    draw();
    resumePreview();
  }
};
let interval = 0;
async function poll() {
  try {
    const [active, seconds, label] =
      await invoke<[boolean, number, string]>("status");
    const blocked = active && label !== "Recording";
    const changed = running !== active || busy !== blocked;
    running = active;
    busy = blocked;
    if (changed || !active) draw();
    if (active) {
      if (el("state").textContent !== label) el("state").textContent = label;
      timer.textContent = [seconds / 3600, (seconds / 60) % 60, seconds % 60]
        .map((n) => String(Math.floor(n)).padStart(2, "0"))
        .join(":");
      message("Stop and save before closing RiCapture.");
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
  generation = 0,
  sequence = 0;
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
// Keep the backing surface attached. Replacing an img on load exposes the
// background for a paint in WebKitGTK, even with an already loaded JPEG.
const surface = document.createElement("canvas");
surface.setAttribute("role", "img");
const paint = surface.getContext("2d", { alpha: false })!;
view.append(surface);
let paintedSource = "";
function syncPreview() {
  const current = ++generation;
  const active = enabled && ready && !document.hidden && !suspended && visible;
  toggle.setAttribute("aria-pressed", String(enabled));
  toggle.classList.toggle("active", enabled);
  toggle.textContent = enabled ? "Hide preview" : "Show preview";
  toggle.disabled = !ready && !enabled;
  const source = screenInput.value + " · " + (area || "Full display");
  if (!active || source !== paintedSource) {
    surface.hidden = true;
    surface.width = 0;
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
  invoke<number>("preview_set", {
    screen: active ? screenInput.value : "",
    region: area,
    quality: mode.value,
  })
    .then((id) => {
      if (current !== generation || !active) return;
      async function next() {
        if (current !== generation) return;
        const image = new Image();
        image.src = "preview://localhost/" + id + "?frame=" + ++sequence;
        try {
          await image.decode();
        } catch {
          if (current !== generation) return;
          const reason = await invoke<string>("preview_error").catch(() => "");
          error(reason || "Preview unavailable. Try another mode.");
          return;
        }
        if (current !== generation) return;
        requestAnimationFrame(() => {
          if (current !== generation) return;
          // Resize only when necessary. A canvas size assignment erases its pixels.
          if (surface.width !== image.naturalWidth)
            surface.width = image.naturalWidth;
          if (surface.height !== image.naturalHeight)
            surface.height = image.naturalHeight;
          paint.drawImage(image, 0, 0);
          if (paintedSource !== source || signal.className !== "connected") {
            paintedSource = source;
            surface.setAttribute("aria-label", "Live preview of " + source);
            surface.hidden = false;
            view.classList.add("has-frame");
            signal.className = "connected";
            signal.textContent = "Live preview";
            signal.title = source;
          }
          void next();
        });
      }
      void next();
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
