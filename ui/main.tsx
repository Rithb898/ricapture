import { useState, useEffect, useRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import {
  AppWindow,
  AudioLines,
  Check,
  Circle,
  FolderOpen,
  Monitor,
  Pause,
  Play,
  RefreshCw,
  Scan,
  SlidersHorizontal,
  Square,
  Video,
  Focus,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field";
import { NativeSelect } from "@/components/ui/native-select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  Command,
  CommandInput,
  CommandList,
  CommandEmpty,
  CommandGroup,
  CommandItem,
} from "@/components/ui/command";
import {
  Accordion,
  AccordionItem,
  AccordionTrigger,
  AccordionContent,
} from "@/components/ui/accordion";
import { Badge } from "@/components/ui/badge";
import { Preview, invoke } from "./preview";
import "./style.css";

type Source = { name: string; description: string };
type Win = Source & { app: string };
type Devices = {
  screens: { name: string; width: number; height: number }[];
  sources: Source[];
};
type Status = [boolean, number, string];
const defaults = {
  screen: "",
  windowMode: false,
  region: "",
  speaker: "",
  mic: "",
  output: "default",
  preset: "demo",
  codec: "h264",
  quality: "preset",
  bitrate: "128k",
};
function initial() {
  try {
    return {
      ...defaults,
      ...JSON.parse(localStorage.getItem("choices") || "{}"),
    } as typeof defaults;
  } catch {
    return defaults;
  }
}
function Choice({
  label,
  value,
  change,
  children,
}: {
  label: string;
  value: string;
  change: (v: string) => void;
  children: ReactNode;
}) {
  return (
    <Field orientation="horizontal">
      <FieldLabel htmlFor={label}>{label}</FieldLabel>
      <NativeSelect
        id={label}
        value={value}
        onChange={(e) => change(e.target.value)}
      >
        {children}
      </NativeSelect>
    </Field>
  );
}
function WindowPicker({
  items,
  selected,
  choose,
  locked,
}: {
  items: Win[];
  selected: string;
  choose: (id: string) => void;
  locked: boolean;
}) {
  const [filter, setFilter] = useState("");
  const matches = items.filter((w) =>
    (w.app + " " + w.description)
      .toLowerCase()
      .includes(filter.trim().toLowerCase()),
  );
  return (
    <Command label="Available windows" shouldFilter={false} loop>
      <CommandInput
        disabled={locked}
        placeholder="Search apps and window titles"
        aria-label="Search windows by app or title"
        value={filter}
        onValueChange={setFilter}
      />
      <div className="countLine">
        <span>
          {filter ? matches.length + " of " : ""}
          {items.length} {items.length === 1 ? "window" : "windows"}
        </span>
        {filter && (
          <Button variant="link" size="xs" onClick={() => setFilter("")}>
            Clear
          </Button>
        )}
      </div>
      <CommandList>
        {!matches.length && (
          <CommandEmpty>
            {items.length
              ? "No matching windows"
              : "No windows exposed by the compositor"}
          </CommandEmpty>
        )}
        <CommandGroup>
          {matches.map((w) => (
            <CommandItem
              key={w.name}
              value={w.name}
              disabled={locked}
              data-current={selected === w.name}
              title={w.app + " · " + w.description}
              onSelect={() => {
                if (!locked) {
                  choose(w.name);
                  setFilter("");
                }
              }}
            >
              <AppWindow />
              <span className="min-w-0 flex-1">
                <b className="block truncate">{w.app || "Application"}</b>
                <small className="block truncate">
                  {w.description || "Untitled window"}
                </small>
              </span>
              {selected === w.name && <Check aria-label="Capture target" />}
            </CommandItem>
          ))}
        </CommandGroup>
      </CommandList>
    </Command>
  );
}
function App() {
  const [p, set] = useState(initial),
    [devices, setDevices] = useState<Devices>({ screens: [], sources: [] });
  const [wins, setWins] = useState<Win[]>([]),
    [key, select] = useState(""),
    [revision, refreshWindows] = useState(0);
  const [loading, load] = useState(true),
    [notice, notify] = useState(""),
    [problem, fail] = useState("");
  const [[active, seconds, status], update] = useState<Status>([
    false,
    0,
    "Ready",
  ]);
  const [count, begin] = useState(0),
    [pending, wait] = useState(false),
    [muted, mute] = useState([false, false]);
  const running = active || !!count || pending,
    locked = loading || running;
  const paused = status === "Paused",
    changing = active && status !== "Recording" && !paused;
  const selected = wins.find((w) => w.name === key);
  const display = devices.screens.find((s) => s.name === p.screen);
  const mode = p.windowMode ? "window" : p.region ? "region" : "display";
  const screen = p.windowMode
    ? selected
      ? "window:" + key
      : ""
    : display
      ? p.screen
      : "";
  const title = p.windowMode
    ? selected?.description || selected?.app || "Choose a window"
    : p.region
      ? "Selected region"
      : display?.name || "Choose a display";
  const detail = p.windowMode
    ? selected?.app || "Window only"
    : p.region
      ? p.region.split(" ")[1]?.replace("x", " × ")
      : display
        ? display.width + " × " + display.height
        : "";
  const patch = (changes: Partial<typeof defaults>) => {
    set((old) => ({ ...old, ...changes }));
    fail("");
    notify("");
  };
  const error = (e: unknown) => fail(String(e));
  async function refresh() {
    load(true);
    fail("");
    notify("");
    try {
      const d = await invoke<Devices>("devices");
      setDevices(d);
      const missing = (name: string) =>
        !!name && name !== "default" && !d.sources.some((s) => s.name === name);
      const lost =
        missing(p.mic) ||
        missing(p.speaker) ||
        (p.screen && !d.screens.some((s) => s.name === p.screen));
      if (lost) fail("Device disconnected. Check your selections.");
      set((old) => ({
        ...old,
        screen: old.screen || d.screens[0]?.name || "",
        mic: missing(old.mic) ? "" : old.mic,
        speaker: missing(old.speaker) ? "" : old.speaker,
        output: missing(old.output) ? "default" : old.output,
      }));
      refreshWindows((x) => x + 1);
    } catch (e) {
      error(e);
    } finally {
      load(false);
    }
  }
  useEffect(() => {
    void refresh();
    void invoke<Status>("status")
      .then((s) => {
        if (s[0]) update(s);
      })
      .catch(error);
  }, []);
  useEffect(() => {
    localStorage.setItem("choices", JSON.stringify(p));
  }, [p]);
  useEffect(() => {
    if (!p.windowMode || running || loading) return;
    let gone = false,
      id = 0;
    async function scan() {
      if (gone) return;
      try {
        if (!document.hidden) {
          const list = await invoke<Win[]>("windows");
          if (gone) return;
          list.sort(
            (a, b) =>
              a.app.localeCompare(b.app) || a.name.localeCompare(b.name),
          );
          setWins(list);
          if (key && !list.some((w) => w.name === key)) {
            select("");
            fail("Window closed. Select another window.");
          }
        }
      } catch (e) {
        if (!gone) {
          setWins([]);
          error(e);
        }
        return;
      }
      id = window.setTimeout(scan, 1800);
    }
    void scan();
    return () => {
      gone = true;
      clearTimeout(id);
    };
  }, [p.windowMode, running, loading, key, revision]);
  async function chooseMode(value: string) {
    if (!value) return;
    if (value === "region") {
      load(true);
      try {
        const region = await invoke<string>("select_region", {
          screen: p.screen,
        });
        patch({ region, windowMode: false });
      } catch (e) {
        error(e);
      } finally {
        load(false);
      }
    } else {
      patch({ windowMode: value === "window", region: "" });
      if (value === "window") refreshWindows((x) => x + 1);
    }
  }
  const timer = useRef(0);
  useEffect(() => {
    return () => {
      clearTimeout(timer.current);
    };
  }, []);
  useEffect(() => {
    if (!active) return;
    let gone = false,
      id = 0;
    async function poll() {
      try {
        const next = await invoke<Status>("status");
        if (gone) return;
        update(next);
        if (!next[0]) {
          if (next[2].startsWith("Error")) fail(next[2]);
          else notify(next[2]);
          return;
        }
      } catch (e) {
        if (!gone) error(e);
      }
      if (!gone) id = window.setTimeout(poll, 300);
    }
    void poll();
    return () => {
      gone = true;
      clearTimeout(id);
    };
  }, [active]);
  async function action(name: string, args?: object) {
    wait(true);
    try {
      await invoke(name, args);
      const next = await invoke<Status>("status");
      update(next);
      if (!next[0]) {
        if (next[2].startsWith("Error")) fail(next[2]);
        else notify(next[2]);
      }
    } catch (e) {
      error(e);
    } finally {
      wait(false);
    }
  }
  function record() {
    if (active) {
      void action("stop");
      return;
    }
    if (count) {
      clearTimeout(timer.current);
      begin(0);
      return;
    }
    fail("");
    notify("");
    mute([false, false]);
    let n = 3;
    function tick() {
      begin(n);
      if (n) {
        n--;
        timer.current = window.setTimeout(tick, 1000);
      } else void action("start", { settings: { ...p, screen } });
    }
    tick();
  }
  const options = (monitor: boolean) =>
    devices.sources
      .filter((s) => s.name.endsWith(".monitor") === monitor)
      .map((s) => (
        <option key={s.name} value={s.name}>
          {s.description.replace(/^Monitor of /, "") || s.name}
        </option>
      ));
  const clock = [seconds / 3600, (seconds / 60) % 60, seconds % 60]
    .map((n) => String(Math.floor(n)).padStart(2, "0"))
    .join(":");
  return (
    <>
      <header>
        <strong>
          <Focus />
          RiCapture
        </strong>
        <div
          role="status"
          className={paused ? "paused" : running ? "live" : ""}
        >
          <span>{count ? "Starting" : active ? status : "Ready"}</span>
          <time>{count || clock}</time>
        </div>
        <Button
          variant="ghost"
          aria-label="Open recordings folder"
          onClick={() => invoke("open_folder").catch(error)}
        >
          <FolderOpen />
          <span>Recordings</span>
        </Button>
      </header>
      <main>
        <Preview
          screen={screen}
          region={p.region}
          title={title}
          detail={detail}
          windowMode={p.windowMode}
          suspended={loading}
        />
        <aside>
          <fieldset disabled={locked}>
            <section>
              <h2>
                <Video />
                Capture
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Refresh devices"
                  title="Refresh devices"
                  onClick={refresh}
                >
                  <RefreshCw />
                </Button>
              </h2>
              <ToggleGroup
                type="single"
                disabled={locked}
                value={mode}
                onValueChange={chooseMode}
                aria-label="Capture source"
              >
                <ToggleGroupItem value="display">
                  <Monitor />
                  Display
                </ToggleGroupItem>
                <ToggleGroupItem value="region" disabled={!display}>
                  <Scan />
                  Region
                </ToggleGroupItem>
                <ToggleGroupItem value="window">
                  <AppWindow />
                  Window
                </ToggleGroupItem>
              </ToggleGroup>
              {p.windowMode ? (
                <WindowPicker
                  locked={locked}
                  items={wins}
                  selected={key}
                  choose={(id) => {
                    select(id);
                    fail("");
                    notify("");
                  }}
                />
              ) : (
                <FieldGroup>
                  <Choice
                    label="Display"
                    value={display ? p.screen : ""}
                    change={(screen) => patch({ screen, region: "" })}
                  >
                    {!display && <option value="">Choose display</option>}
                    {devices.screens.map((s) => (
                      <option key={s.name} value={s.name}>
                        {s.name} · {s.width} × {s.height}
                      </option>
                    ))}
                  </Choice>
                  {p.region && (
                    <Button
                      variant="outline"
                      onClick={() => chooseMode("region")}
                    >
                      Redraw region · {detail}
                    </Button>
                  )}
                </FieldGroup>
              )}
            </section>
            <section>
              <h2>
                <AudioLines />
                Audio
              </h2>
              <FieldGroup>
                <Field orientation="horizontal">
                  <FieldLabel htmlFor="system">Record system audio</FieldLabel>
                  <Switch
                    id="system"
                    disabled={locked}
                    checked={!!p.speaker}
                    onCheckedChange={(on) =>
                      patch({ speaker: on ? p.output : "" })
                    }
                  />
                </Field>
                {p.speaker && (
                  <Choice
                    label="Output"
                    value={p.speaker}
                    change={(speaker) => patch({ speaker, output: speaker })}
                  >
                    <option value="default">Default output</option>
                    {options(true)}
                  </Choice>
                )}
                {p.windowMode && p.speaker && (
                  <small>Includes all apps playing through this output.</small>
                )}
                <Choice
                  label="Microphone"
                  value={p.mic}
                  change={(mic) => patch({ mic })}
                >
                  <option value="">Off</option>
                  {options(false)}
                </Choice>
              </FieldGroup>
            </section>
            <section>
              <h2>
                <SlidersHorizontal />
                Recording
              </h2>
              <FieldGroup>
                <Choice
                  label="Preset"
                  value={p.preset}
                  change={(preset) => patch({ preset })}
                >
                  <option value="demo">Client demo · 1080p30</option>
                  <option value="meeting">Meeting · 720p15</option>
                  <option value="ai">AI feedback · 900p12</option>
                </Choice>
                <Accordion type="single" collapsible>
                  <AccordionItem value="encoding">
                    <AccordionTrigger>
                      Encoding
                      <Badge variant="secondary">
                        {p.codec === "hevc" ? "HEVC" : "H.264"} · QP{" "}
                        {p.quality === "preset"
                          ? (
                              { demo: 19, meeting: 28, ai: 24 } as Record<
                                string,
                                number
                              >
                            )[p.preset]
                          : p.quality}
                      </Badge>
                    </AccordionTrigger>
                    <AccordionContent>
                      <FieldGroup>
                        <Choice
                          label="Intel encoder"
                          value={p.codec}
                          change={(codec) => patch({ codec })}
                        >
                          <option value="h264">H.264 · Compatible</option>
                          <option value="hevc">HEVC · Limited playback</option>
                        </Choice>
                        <Choice
                          label="Quality"
                          value={p.quality}
                          change={(quality) => patch({ quality })}
                        >
                          <option value="preset">Use preset</option>
                          <option value="20">Sharp · QP 20</option>
                          <option value="24">Balanced · QP 24</option>
                          <option value="28">Compact · QP 28</option>
                        </Choice>
                        {(p.mic || p.speaker) && (
                          <Choice
                            label="Stereo AAC"
                            value={p.bitrate}
                            change={(bitrate) => patch({ bitrate })}
                          >
                            {[96, 128, 160].map((n) => (
                              <option key={n} value={n + "k"}>
                                {n} kbps
                              </option>
                            ))}
                          </Choice>
                        )}
                      </FieldGroup>
                    </AccordionContent>
                  </AccordionItem>
                </Accordion>
              </FieldGroup>
            </section>
          </fieldset>
          <footer>
            {(problem || notice) && (
              <p role="status" className={problem ? "error" : ""}>
                {problem || notice}
              </p>
            )}
            {active && (p.mic || p.speaker) && (
              <div className="mix">
                {["system", "mic"].map(
                  (name, i) =>
                    (i ? p.mic : p.speaker) && (
                      <Button
                        key={name}
                        variant="outline"
                        aria-pressed={muted[i]}
                        onClick={async () => {
                          try {
                            await invoke("mute", {
                              mic: !!i,
                              muted: !muted[i],
                            });
                            mute((prev) =>
                              prev.map((v, j) => (j === i ? !muted[i] : v)),
                            );
                          } catch (e) {
                            error(e);
                          }
                        }}
                      >
                        {muted[i] ? "Unmute " : "Mute "}
                        {name}
                      </Button>
                    ),
                )}
              </div>
            )}
            <div className="actions">
              {active && (
                <Button
                  variant="outline"
                  disabled={changing || pending}
                  onClick={() => action("pause", { paused: !paused })}
                >
                  {paused ? <Play /> : <Pause />}
                  {paused ? "Resume" : "Pause"}
                </Button>
              )}
              <Button
                id="record"
                size="lg"
                disabled={
                  pending ||
                  changing ||
                  (!active && !count && (!screen || loading))
                }
                onClick={record}
              >
                {active ? (
                  <Square fill="currentColor" />
                ) : (
                  <Circle fill="currentColor" />
                )}
                {active
                  ? "Stop and save"
                  : count
                    ? "Cancel countdown"
                    : "Start recording"}
              </Button>
            </div>
          </footer>
        </aside>
      </main>
    </>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
