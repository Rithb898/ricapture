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
  note.textContent = text;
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
  btn("region").textContent = area
    ? area.split(" ")[1] + " · Redraw"
    : "Draw region";
  btn("region").title = area;
  btn("region").classList.toggle("active", !!area);
  btn("full").classList.toggle("active", !area);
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
  busy = true;
  draw();
  try {
    const prev = JSON.parse(localStorage.getItem("choices") || "{}");
    const d = await invoke<Devices>("devices");
    screenInput.replaceChildren(
      ...d.screens.map(
        (s) =>
          new Option(s.name + "  ·  " + s.width + " × " + s.height, s.name),
      ),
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
  }
}
fields.onchange = (e) => {
  if (e.target === screenInput) area = "";
  save();
};
btn("refresh").onclick = refresh;
btn("folder").onclick = () => invoke("open_folder").catch(fail);
btn("full").onclick = () => {
  area = "";
  save();
};
btn("region").onclick = async () => {
  busy = true;
  draw();
  try {
    area = await invoke<string>("select_region");
    save();
  } catch {
    message("Selection cancelled or slurp unavailable.");
  } finally {
    busy = false;
    draw();
  }
};
let interval = 0;
async function poll() {
  try {
    const [active, seconds, label] =
      await invoke<[boolean, number, string]>("status");
    running = active;
    busy = active && label !== "Recording";
    draw();
    if (active) {
      el("state").textContent = label;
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
refresh().then(async () => {
  if ((await invoke<[boolean]>("status"))[0]) poll();
});
