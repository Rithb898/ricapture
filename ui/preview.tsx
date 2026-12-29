import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Eye, EyeOff, Monitor, AppWindow, Scan } from "lucide-react";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
declare global {
  interface Window {
    __TAURI__: { core: { invoke<T>(name: string, args?: object): Promise<T> } };
  }
}
export const invoke = window.__TAURI__.core.invoke;

export function Preview({
  windowMode,
  screen,
  region,
  title,
  detail,
  suspended,
}: {
  windowMode: boolean;
  screen: string;
  region: string;
  title: string;
  detail: string;
  suspended: boolean;
}) {
  const view = useRef<HTMLDivElement>(null);
  const [enabled, setEnabled] = useState(false),
    [visible, setVisible] = useState(!document.hidden);
  const [quality, setQuality] = useState(() => {
    const q = localStorage.getItem("previewMode");
    return q === "balanced" || q === "economy" ? q : "high";
  });
  const [backend, setBackend] = useState(""),
    [error, setError] = useState("");
  const active = enabled && visible && !suspended && !!screen;
  const app = screen.startsWith("window:");
  const Icon = windowMode ? AppWindow : region ? Scan : Monitor;
  useLayoutEffect(() => {
    const node = view.current!;
    function position() {
      const r = node.getBoundingClientRect();
      void invoke("preview_bounds", {
        bounds: {
          x: Math.round(r.left) + 1,
          y: Math.round(r.top) + 1,
          width: Math.round(r.width) - 2,
          height: Math.round(r.height) - 2,
        },
      });
    }
    const observer = new ResizeObserver(position);
    observer.observe(node);
    const visibility = () => setVisible(!document.hidden);
    const hide = () => setVisible(false);
    const intersection = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting && !document.hidden),
    );
    intersection.observe(node);
    position();
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", hide);
    window.addEventListener("pageshow", visibility);
    window.addEventListener("resize", position);
    return () => {
      observer.disconnect();
      intersection.disconnect();
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", visibility);
      window.removeEventListener("resize", position);
    };
  }, []);
  useEffect(() => {
    setBackend("");
    setError("");
  }, [screen, region]);
  useEffect(() => {
    let disposed = false,
      timer = 0;
    localStorage.setItem("previewMode", quality);
    if (!active) setBackend("");
    async function run() {
      try {
        const id = await invoke<number>("preview_set", {
          screen: active ? screen : "",
          region,
          quality,
        });
        if (!active || disposed) return;
        async function check() {
          try {
            const [session, painted, reason, direct] =
              await invoke<[number, number, string, boolean]>("preview_status");
            if (disposed || id !== session) return;
            if (reason) throw reason;
            if (painted)
              setBackend(
                app
                  ? "Window / OpenGL"
                  : direct
                    ? "DMA-BUF / OpenGL"
                    : "wf-recorder / OpenGL",
              );
            timer = window.setTimeout(check, painted ? 500 : 100);
          } catch (e) {
            fail(e);
          }
        }
        void check();
      } catch (e) {
        fail(e);
      }
    }
    function fail(e: unknown) {
      if (!disposed) {
        setError(String(e));
        setEnabled(false);
      }
    }
    void run();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [active, screen, region, quality, app]);
  return (
    <section className="preview">
      <div className="tools">
        <span
          title={backend}
          className={backend ? "connected" : ""}
          role="status"
        >
          {!enabled
            ? "Preview off"
            : !active
              ? "Paused"
              : backend
                ? "Live preview"
                : "Connecting…"}
        </span>
        <NativeSelect
          aria-label="Preview quality"
          value={quality}
          onChange={(e) => setQuality(e.target.value)}
        >
          <option value="high">High · 1080p30</option>
          <option value="balanced">Balanced · 720p30</option>
          <option value="economy">Economy · 540p15</option>
        </NativeSelect>
        <Button
          variant="outline"
          aria-pressed={enabled}
          disabled={!screen && !enabled}
          onClick={() => {
            setError("");
            setEnabled(!enabled);
          }}
        >
          {enabled ? <EyeOff /> : <Eye />}
          {enabled ? "Hide" : "Preview"}
        </Button>
      </div>
      <div className="canvas" ref={view}>
        <div className="standby">
          <div className="reticle">
            <Icon />
          </div>
          <strong>{error || title}</strong>
          <span>{detail}</span>
          {!enabled && screen && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setError("");
                setEnabled(true);
              }}
            >
              <Eye />
              Show preview
            </Button>
          )}
        </div>
      </div>
      <div className="caption">
        <span className="truncate">{title}</span>
        <span>{detail}</span>
      </div>
    </section>
  );
}
