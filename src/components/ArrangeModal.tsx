// « Arrange windows » (Richard, 2026-12-18): pick a layout for each screen, put windows on its frames, Apply. Meant
// for several Claude / Codex / terminal windows across the ultrawide with one more on the portrait screen; Windows'
// own snap layouts are not touched. English by design, like the Setup Wizard.

import { Check, LayoutGrid, Sparkles, Wand2, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { AppIcon } from "./AppIcon";
import { errorMessage, ipc } from "../lib/ipc";
import type { ArrangeScreen } from "../lib/ipc";
import type { AppEntry } from "../types/lucent";

interface Frame {
  col: number;
  row: number;
  cs: number;
  rs: number;
}

interface Layout {
  id: string;
  label: string;
  cols: number;
  rows: number;
  frames: Frame[];
  /** Offered on landscape screens, portrait ones, or both. */
  fits: "wide" | "tall" | "any";
}

const grid = (cols: number, rows: number): Frame[] =>
  Array.from({ length: cols * rows }, (_, i) => ({ col: i % cols, row: Math.floor(i / cols), cs: 1, rs: 1 }));

export const LAYOUTS: Layout[] = [
  { id: "off", label: "Leave this screen alone", cols: 1, rows: 1, frames: [], fits: "any" },
  { id: "full", label: "One window", cols: 1, rows: 1, frames: grid(1, 1), fits: "any" },
  { id: "c2", label: "2 columns", cols: 2, rows: 1, frames: grid(2, 1), fits: "wide" },
  { id: "c3", label: "3 columns", cols: 3, rows: 1, frames: grid(3, 1), fits: "wide" },
  { id: "c4", label: "4 columns", cols: 4, rows: 1, frames: grid(4, 1), fits: "wide" },
  { id: "c5", label: "5 columns", cols: 5, rows: 1, frames: grid(5, 1), fits: "wide" },
  { id: "c6", label: "6 columns", cols: 6, rows: 1, frames: grid(6, 1), fits: "wide" },
  { id: "wide-mid", label: "Wide centre, 2 sides", cols: 4, rows: 1, frames: [{ col: 0, row: 0, cs: 1, rs: 1 }, { col: 1, row: 0, cs: 2, rs: 1 }, { col: 3, row: 0, cs: 1, rs: 1 }], fits: "wide" },
  { id: "main-2", label: "Main + 2 stacked", cols: 5, rows: 2, frames: [{ col: 0, row: 0, cs: 3, rs: 2 }, { col: 3, row: 0, cs: 2, rs: 1 }, { col: 3, row: 1, cs: 2, rs: 1 }], fits: "wide" },
  {
    id: "main-4",
    label: "Main + 4",
    cols: 4,
    rows: 2,
    frames: [{ col: 0, row: 0, cs: 2, rs: 2 }, { col: 2, row: 0, cs: 1, rs: 1 }, { col: 3, row: 0, cs: 1, rs: 1 }, { col: 2, row: 1, cs: 1, rs: 1 }, { col: 3, row: 1, cs: 1, rs: 1 }],
    fits: "wide",
  },
  { id: "g22", label: "2 x 2", cols: 2, rows: 2, frames: grid(2, 2), fits: "any" },
  { id: "g32", label: "3 x 2", cols: 3, rows: 2, frames: grid(3, 2), fits: "wide" },
  { id: "g42", label: "4 x 2", cols: 4, rows: 2, frames: grid(4, 2), fits: "wide" },
  { id: "r2", label: "2 rows", cols: 1, rows: 2, frames: grid(1, 2), fits: "tall" },
  { id: "r3", label: "3 rows", cols: 1, rows: 3, frames: grid(1, 3), fits: "tall" },
  { id: "r4", label: "4 rows", cols: 1, rows: 4, frames: grid(1, 4), fits: "tall" },
  { id: "tall-main", label: "Main over 1", cols: 1, rows: 3, frames: [{ col: 0, row: 0, cs: 1, rs: 2 }, { col: 0, row: 2, cs: 1, rs: 1 }], fits: "tall" },
  { id: "g23", label: "2 x 3", cols: 2, rows: 3, frames: grid(2, 3), fits: "tall" },
];

const layoutOf = (id: string | undefined) => LAYOUTS.find((l) => l.id === id) ?? LAYOUTS[0];
const isTall = (s: ArrangeScreen) => s.height > s.width;

/** What a screen starts on: one window on a portrait screen, columns that stay wide enough to read elsewhere. */
export function defaultLayout(s: ArrangeScreen): string {
  if (isTall(s)) return "full";
  const ratio = s.width / Math.max(1, s.height);
  return ratio >= 2.1 ? "c4" : ratio >= 1.5 ? "c2" : "full";
}

/** Claude, Codex and the other AI / coding windows: by program, or by what the title says (a browser tab, a PWA). */
export function isAiWindow(appName: string, exePath: string | null, title: string): boolean {
  const exe = (exePath ?? "").split(/[\\/]/).pop()?.toLowerCase() ?? "";
  const byProgram = /^(claude|codex|chatgpt|cursor|windsurf|code|code - insiders|zed|warp|wezterm|wezterm-gui|alacritty|windowsterminal|wt|powershell|pwsh|cmd|antigravity|gemini|copilot|lmstudio|ollama|kiro|trae)(\.exe)?$/;
  if (byProgram.test(exe) || byProgram.test(appName.toLowerCase())) return true;
  return /\b(claude|codex|chatgpt|gemini|copilot|cursor|aider|opencode|antigravity)\b/i.test(`${appName} ${title}`);
}

interface Win {
  hwnd: number;
  title: string;
  app: string;
  iconKey: string;
  ai: boolean;
}

const STORE = "herzbar.arrange.v1";
interface Stored {
  pick: Record<string, string>;
  assign: Record<string, { hwnd: number; title: string }>;
  filter: "ai" | "all";
  /** Alt+Tab to one arranged window brings the others up with it. On unless he turned it off. */
  together?: boolean;
}

function loadStored(): Stored {
  try {
    const raw = JSON.parse(localStorage.getItem(STORE) ?? "{}") as Partial<Stored>;
    return { pick: raw.pick ?? {}, assign: raw.assign ?? {}, filter: raw.filter === "all" ? "all" : "ai", together: raw.together !== false };
  } catch {
    return { pick: {}, assign: {}, filter: "ai" };
  }
}

const frameKey = (screen: string, index: number) => `${screen}|${index}`;

/** A layout drawn small: the choice chips. */
function LayoutGlyph({ layout, tall, active }: { layout: Layout; tall: boolean; active: boolean }) {
  const [w, h] = tall ? [18, 28] : [38, 22];
  return (
    <svg width={w} height={h} viewBox={`0 0 ${w} ${h}`} aria-hidden>
      {layout.frames.length === 0 ? (
        <>
          <rect x={0.75} y={0.75} width={w - 1.5} height={h - 1.5} rx={3} fill="none" stroke="currentColor" strokeOpacity={0.45} strokeDasharray="3 2.5" />
          <line x1={w / 2 - 4} y1={h / 2} x2={w / 2 + 4} y2={h / 2} stroke="currentColor" strokeOpacity={0.6} strokeWidth={1.5} strokeLinecap="round" />
        </>
      ) : (
        layout.frames.map((f, i) => (
          <rect
            key={i}
            x={(f.col / layout.cols) * w + 0.75}
            y={(f.row / layout.rows) * h + 0.75}
            width={(f.cs / layout.cols) * w - 1.5}
            height={(f.rs / layout.rows) * h - 1.5}
            rx={2}
            fill="currentColor"
            fillOpacity={active ? 0.95 : 0.42}
          />
        ))
      )}
    </svg>
  );
}

export function ArrangeModal() {
  const stored = useMemo(loadStored, []);
  const [screens, setScreens] = useState<ArrangeScreen[]>([]);
  const [apps, setApps] = useState<AppEntry[]>([]);
  const [pick, setPick] = useState<Record<string, string>>(stored.pick);
  const [assign, setAssign] = useState<Record<string, number>>({});
  const [restored, setRestored] = useState(false);
  const [sel, setSel] = useState<string | null>(null);
  const [filter, setFilter] = useState<"ai" | "all">(stored.filter);
  const [together, setTogether] = useState(stored.together !== false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** hwnd → the smallest visible width / height the app accepts, at the scale the window has now. */
  const [mins, setMins] = useState<Map<number, { w: number; h: number; scale: number }>>(new Map());
  const [hotkey, setHotkey] = useState("");

  const refresh = useCallback(() => {
    void ipc.arrangeScreens().then((s) => setScreens(s ?? []), () => undefined);
    void ipc.listApps().then((a) => setApps(a ?? []), () => undefined);
  }, []);
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, 2500);
    window.addEventListener("focus", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [refresh]);

  const windows = useMemo<Win[]>(
    () => apps.flatMap((a) => a.windows.map((w) => ({ hwnd: w.hwnd, title: w.title, app: a.name, iconKey: a.iconKey, ai: isAiWindow(a.name, a.exePath, w.title) }))),
    [apps],
  );
  const byHwnd = useMemo(() => new Map(windows.map((w) => [w.hwnd, w])), [windows]);
  const hwndKey = windows.map((w) => w.hwnd).join(",");
  useEffect(() => {
    if (!hwndKey) return;
    void ipc
      .arrangeMinSizes(hwndKey.split(",").map(Number))
      .then((rows) => setMins(new Map((rows ?? []).map(([hwnd, w, h, scale]) => [hwnd, { w, h, scale }]))))
      .catch(() => undefined);
  }, [hwndKey]);
  useEffect(() => {
    void ipc.arrangeGroup().then((g) => setHotkey(g?.hotkey ?? "")).catch(() => undefined);
  }, []);
  const aiCount = windows.filter((w) => w.ai).length;
  // Nothing AI-like open: the short list would be empty, so show everything.
  const shown = filter === "ai" && aiCount > 0 ? windows.filter((w) => w.ai) : windows;

  const layouts = useMemo(() => new Map(screens.map((s) => [s.name, layoutOf(pick[s.name] ?? defaultLayout(s))])), [screens, pick]);
  /** Every frame of every screen, left screen first: the order frames fill in. */
  const frames = useMemo(() => screens.flatMap((s) => (layouts.get(s.name)?.frames ?? []).map((_, i) => frameKey(s.name, i))), [screens, layouts]);

  /** How much wider (in that screen's pixels) the window's minimum is than this frame; 0 when it fits or is unknown. */
  const shortBy = useCallback(
    (hwnd: number | undefined, screen: ArrangeScreen, layout: Layout, f: Frame) => {
      const min = hwnd === undefined ? undefined : mins.get(hwnd);
      if (!min) return 0;
      // The app's minimum grows with the screen's scale (a 150 % screen needs 1.5x the pixels).
      const need = (min.w * (screen.scale || 1)) / (min.scale || 1);
      const have = Math.floor((screen.width * f.cs) / layout.cols);
      return need > have + 2 ? Math.round(need - have) : 0;
    },
    [mins],
  );

  // Last time's windows go back on their frames when they are still open (same window, else the same title).
  useEffect(() => {
    if (restored || screens.length === 0 || windows.length === 0) return;
    const next: Record<string, number> = {};
    const taken = new Set<number>();
    for (const key of frames) {
      const was = stored.assign[key];
      if (!was) continue;
      const hit = windows.find((w) => w.hwnd === was.hwnd && !taken.has(w.hwnd)) ?? windows.find((w) => w.title === was.title && !taken.has(w.hwnd));
      if (hit) {
        next[key] = hit.hwnd;
        taken.add(hit.hwnd);
      }
    }
    setAssign(next);
    setRestored(true);
  }, [restored, screens, windows, frames, stored]);

  // Frames that no longer exist (another layout picked, a screen unplugged) and closed windows drop out.
  const live = useMemo(() => {
    const out: Record<string, number> = {};
    for (const key of frames) {
      const hwnd = assign[key];
      if (hwnd !== undefined && byHwnd.has(hwnd)) out[key] = hwnd;
    }
    return out;
  }, [assign, frames, byHwnd]);
  const placedOn = useMemo(() => new Map(Object.entries(live).map(([k, h]) => [h, k])), [live]);
  const firstEmpty = useCallback((from: Record<string, number>, after?: string) => {
    const start = after ? frames.indexOf(after) + 1 : 0;
    return [...frames.slice(start), ...frames.slice(0, start)].find((k) => from[k] === undefined) ?? null;
  }, [frames]);
  const target = sel && frames.includes(sel) ? sel : firstEmpty(live);

  const put = (hwnd: number) => {
    setError(null);
    const at = placedOn.get(hwnd);
    if (at) {
      // A second click takes it off again.
      const next = { ...live };
      delete next[at];
      setAssign(next);
      setSel(at);
      return;
    }
    if (!target) {
      setError("Every frame has a window. Click a frame to replace it, or pick a layout with more frames.");
      return;
    }
    const next = { ...live, [target]: hwnd };
    setAssign(next);
    setSel(firstEmpty(next, target));
  };

  const fill = () => {
    const next = { ...live };
    const free = shown.filter((w) => !placedOn.has(w.hwnd));
    for (const key of frames) {
      if (next[key] === undefined && free.length) next[key] = free.shift()!.hwnd;
    }
    setAssign(next);
    setSel(firstEmpty(next));
  };

  const count = Object.keys(live).length;
  /** Placed windows whose app will not shrink to their frame: they would overlap their neighbour. */
  const tight = Object.entries(live).filter(([key, hwnd]) => {
    const name = key.slice(0, key.lastIndexOf("|"));
    const screen = screens.find((sc) => sc.name === name);
    const layout = layouts.get(name);
    const f = layout?.frames[Number(key.slice(key.lastIndexOf("|") + 1))];
    return !!screen && !!layout && !!f && shortBy(hwnd, screen, layout, f) > 0;
  }).length;
  const close = () => void ipc.closeWindow("arrange");
  const apply = async () => {
    if (busy || count === 0) return;
    setBusy(true);
    setError(null);
    try {
      const placements = Object.entries(live).map(([key, hwnd]) => {
        const [screen, index] = [key.slice(0, key.lastIndexOf("|")), Number(key.slice(key.lastIndexOf("|") + 1))];
        const layout = layouts.get(screen)!;
        const f = layout.frames[index];
        return { hwnd, screen, cols: layout.cols, rows: layout.rows, col: f.col, row: f.row, colSpan: f.cs, rowSpan: f.rs };
      });
      const keep: Stored = { pick: Object.fromEntries(screens.map((s) => [s.name, layouts.get(s.name)!.id])), assign: {}, filter, together };
      for (const [key, hwnd] of Object.entries(live)) keep.assign[key] = { hwnd, title: byHwnd.get(hwnd)?.title ?? "" };
      try {
        localStorage.setItem(STORE, JSON.stringify(keep));
      } catch {
        /* a private profile: the layout is simply not remembered */
      }
      await ipc.arrangeApply(placements, together);
      close();
    } catch (e) {
      setError(errorMessage(e));
      setBusy(false);
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
      if (e.key === "Enter") void apply();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  // The screens drawn to scale, where they really are.
  const MAP_W = 1012;
  const MAP_H = 286;
  const bounds = useMemo(() => {
    if (screens.length === 0) return { x: 0, y: 0, scale: 1, w: 0, h: 0 };
    const x0 = Math.min(...screens.map((s) => s.x));
    const y0 = Math.min(...screens.map((s) => s.y));
    const x1 = Math.max(...screens.map((s) => s.x + s.width));
    const y1 = Math.max(...screens.map((s) => s.y + s.height));
    const scale = Math.min(MAP_W / (x1 - x0), MAP_H / (y1 - y0));
    return { x: x0, y: y0, scale, w: (x1 - x0) * scale, h: (y1 - y0) * scale };
  }, [screens]);

  return (
    <div className="flex h-full w-full p-3">
      <div className="lb-menu flex h-full w-full flex-col overflow-hidden rounded-[26px]" style={{ color: "var(--lb-text)" }}>
        <div data-tauri-drag-region className="flex items-center gap-3 px-5 pb-2 pt-4">
          <LayoutGrid size={17} className="shrink-0 lb-muted" />
          <div data-tauri-drag-region className="shrink-0 whitespace-nowrap text-[17px] font-semibold">
            Arrange windows
          </div>
          <div data-tauri-drag-region className="min-w-0 flex-1 truncate text-[12px] lb-muted">
            Pick a layout for each screen, then click a window to drop it on the highlighted frame.
          </div>
          <button className="lb-icon-btn h-8 w-8" onClick={close} aria-label="Close">
            <X size={16} />
          </button>
        </div>

        {/* The screens */}
        <div className="flex shrink-0 items-center justify-center px-5" style={{ height: MAP_H + 8 }}>
          <div className="relative" style={{ width: bounds.w, height: bounds.h }} data-testid="arrange-map">
            {screens.map((s, si) => {
              const layout = layouts.get(s.name)!;
              return (
                <div
                  key={s.name}
                  className="absolute overflow-hidden rounded-[10px]"
                  style={{
                    left: (s.x - bounds.x) * bounds.scale,
                    top: (s.y - bounds.y) * bounds.scale,
                    width: s.width * bounds.scale,
                    height: s.height * bounds.scale,
                    background: "rgba(0,0,0,0.32)",
                    border: "1px solid rgba(255,255,255,0.16)",
                  }}
                  data-testid={`arrange-screen-${si}`}
                >
                  {layout.frames.length === 0 && <div className="flex h-full w-full items-center justify-center text-[11.5px] lb-muted">Screen {si + 1} · left as it is</div>}
                  {layout.frames.map((f, i) => {
                    const key = frameKey(s.name, i);
                    const win = live[key] !== undefined ? byHwnd.get(live[key]) : undefined;
                    const short = shortBy(live[key], s, layout, f);
                    const on = key === target;
                    return (
                      <button
                        key={key}
                        data-testid={`arrange-frame-${si}-${i}`}
                        className="lb-focus absolute flex flex-col items-center justify-center gap-1 overflow-hidden rounded-[7px] border-none px-1 text-center"
                        style={{
                          left: `calc(${(f.col / layout.cols) * 100}% + 3px)`,
                          top: `calc(${(f.row / layout.rows) * 100}% + 3px)`,
                          width: `calc(${(f.cs / layout.cols) * 100}% - 6px)`,
                          height: `calc(${(f.rs / layout.rows) * 100}% - 6px)`,
                          background: win ? "rgba(10,132,255,0.22)" : "rgba(255,255,255,0.07)",
                          boxShadow: short ? "inset 0 0 0 2px var(--lb-amber)" : on ? "inset 0 0 0 2px var(--lb-accent)" : win ? "inset 0 0 0 1px rgba(10,132,255,0.55)" : "inset 0 0 0 1px rgba(255,255,255,0.12)",
                          color: "var(--lb-text)",
                          cursor: "pointer",
                        }}
                        title={win ? (short ? `${win.app} will not shrink this far: its smallest width is ${short} px wider than this frame, so it would overlap its neighbour` : `${win.app}: ${win.title} (click to choose another window)`) : "Click, then click a window below"}
                        data-tight={short ? "true" : undefined}
                        onClick={() => {
                          setError(null);
                          if (win && on) {
                            const next = { ...live };
                            delete next[key];
                            setAssign(next);
                          }
                          setSel(key);
                        }}
                      >
                        {win ? (
                          <>
                            <AppIcon iconKey={win.iconKey} size={22} />
                            <span className="w-full truncate text-[10.5px] font-medium leading-tight">{win.title || win.app}</span>
                          </>
                        ) : (
                          <span className="text-[13px] font-semibold tabular-nums" style={{ opacity: on ? 1 : 0.5 }}>
                            {frames.indexOf(key) + 1}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>
              );
            })}
          </div>
        </div>

        {/* A layout per screen */}
        <div className="flex shrink-0 flex-col gap-1.5 px-5 pb-2 pt-1">
          {screens.map((s, si) => {
            const current = layouts.get(s.name)!;
            const tall = isTall(s);
            return (
              <div key={s.name} className="flex items-center gap-2">
                <div className="w-[196px] shrink-0 truncate whitespace-nowrap text-[12px]">
                  <span className="font-semibold">Screen {si + 1}</span>
                  <span className="lb-muted">
                    {" "}
                    · {s.width}×{s.height}
                    {s.primary ? " · main" : ""}
                  </span>
                </div>
                <div className="lb-noscroll flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
                  {LAYOUTS.filter((l) => l.fits === "any" || l.fits === (tall ? "tall" : "wide")).map((l) => {
                    const active = l.id === current.id;
                    // Would a window already on this screen refuse this layout's narrowest frame?
                    const placed = Object.entries(live).filter(([key]) => key.startsWith(`${s.name}|`)).map(([, hwnd]) => hwnd);
                    const narrowest = l.frames.reduce<Frame | null>((a, f) => (a === null || f.cs < a.cs ? f : a), null);
                    const cramped = !!narrowest && placed.some((hwnd) => shortBy(hwnd, s, l, narrowest) > 0);
                    return (
                      <button
                        key={l.id}
                        data-testid={`arrange-layout-${si}-${l.id}`}
                        className="lb-focus flex shrink-0 items-center justify-center rounded-[9px] border-none px-1.5 py-1"
                        style={{ background: active ? "var(--lb-accent)" : "var(--lb-card)", color: active ? "#fff" : "var(--lb-text)", cursor: "pointer", opacity: cramped && !active ? 0.38 : 1 }}
                        title={cramped ? `${l.label}: too narrow for a window placed on this screen` : l.label}
                        data-cramped={cramped ? "true" : undefined}
                        aria-label={`Screen ${si + 1}: ${l.label}`}
                        aria-pressed={active}
                        onClick={() => {
                          setPick((p) => ({ ...p, [s.name]: l.id }));
                          setSel(null);
                          setError(null);
                        }}
                      >
                        <LayoutGlyph layout={l} tall={tall} active={active} />
                      </button>
                    );
                  })}
                </div>
                <div className="w-[130px] shrink-0 truncate text-right text-[11.5px] lb-muted">{current.label}</div>
              </div>
            );
          })}
        </div>

        {/* The windows */}
        <div className="flex shrink-0 items-center gap-2 px-5 pb-1.5 pt-1">
          <div className="text-[12px] font-semibold">Windows</div>
          <div className="flex rounded-full p-0.5" style={{ background: "var(--lb-card)" }}>
            {(["ai", "all"] as const).map((f) => (
              <button
                key={f}
                data-testid={`arrange-filter-${f}`}
                className="lb-focus flex items-center gap-1 rounded-full border-none px-2.5 py-0.5 text-[11.5px]"
                style={{ background: filter === f ? "var(--lb-accent)" : "transparent", color: filter === f ? "#fff" : "var(--lb-text)", cursor: "pointer" }}
                onClick={() => setFilter(f)}
              >
                {f === "ai" ? <Sparkles size={11} /> : null}
                {f === "ai" ? `AI & code (${aiCount})` : `All (${windows.length})`}
              </button>
            ))}
          </div>
          {filter === "ai" && aiCount === 0 && windows.length > 0 && <div className="text-[11.5px] lb-muted">No AI or code window is open, so every window is listed.</div>}
        </div>
        <div className="lb-thin-scroll grid min-h-0 flex-1 auto-rows-min grid-cols-3 gap-1.5 overflow-y-auto px-5 pb-2" data-testid="arrange-windows">
          {shown.map((w) => {
            const at = placedOn.get(w.hwnd);
            return (
              <button
                key={w.hwnd}
                data-testid="arrange-window"
                className="lb-focus flex min-w-0 items-center gap-2 rounded-[12px] border-none px-2.5 py-1.5 text-left"
                style={{ background: at ? "rgba(10,132,255,0.2)" : "var(--lb-card)", color: "var(--lb-text)", cursor: "pointer" }}
                title={at ? "On a frame: click to take it off" : "Click to put it on the highlighted frame"}
                onClick={() => put(w.hwnd)}
              >
                <AppIcon iconKey={w.iconKey} size={22} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[12px] font-medium">{w.title || w.app}</span>
                  <span className="block truncate text-[10.5px] lb-muted">{w.app}</span>
                </span>
                {at && (
                  <span className="flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full px-1 text-[10.5px] font-semibold tabular-nums" style={{ background: "var(--lb-accent)", color: "#fff" }}>
                    {frames.indexOf(at) + 1}
                  </span>
                )}
              </button>
            );
          })}
          {shown.length === 0 && <div className="col-span-full py-6 text-center text-[12px] lb-muted">No open windows.</div>}
        </div>

        {/* Actions */}
        <div className="flex shrink-0 items-center gap-2 px-5 pb-4 pt-2">
          <button
            data-testid="arrange-fill"
            className="lb-focus flex items-center gap-1.5 rounded-full border-none px-3 py-1.5 text-[12px]"
            style={{ background: "var(--lb-card)", color: "var(--lb-text)", cursor: "pointer" }}
            title="Put the listed windows on the empty frames, in order"
            onClick={fill}
          >
            <Wand2 size={13} /> Fill the frames
          </button>
          <button
            className="lb-focus rounded-full border-none px-3 py-1.5 text-[12px]"
            style={{ background: "var(--lb-card)", color: "var(--lb-text)", cursor: "pointer" }}
            onClick={() => {
              setAssign({});
              setSel(null);
              setError(null);
            }}
          >
            Clear
          </button>
          <button
            data-testid="arrange-tidy"
            className="lb-focus rounded-full border-none px-3 py-1.5 text-[12px]"
            style={{ background: "var(--lb-card)", color: "var(--lb-text)", cursor: "pointer" }}
            title="Every screen's open windows side by side in a neat grid, no picking needed"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              void ipc
                .setupLayoutsTidy()
                .then(() => close())
                .catch((e) => setError(errorMessage(e)))
                .finally(() => setBusy(false));
            }}
          >
            Tidy now
          </button>
          <div className="min-w-0 flex-1 truncate text-[12px]" style={{ color: error ? "var(--lb-red)" : tight > 0 ? "var(--lb-amber)" : "var(--lb-muted)" }} data-testid="arrange-status">
            {error ??
              (frames.length === 0
                ? "Pick a layout for at least one screen."
                : tight > 0
                  ? `${tight} ${tight === 1 ? "window is" : "windows are"} wider than ${tight === 1 ? "its" : "their"} frame (amber) and would overlap. Pick fewer columns.`
                  : `${count} of ${frames.length} frames have a window.${together && hotkey ? ` ${hotkey} brings them up together.` : ""}`)}
          </div>
          <label className="flex shrink-0 cursor-pointer items-center gap-1.5 text-[12px]" title="Alt+Tab or click to one of these windows and the others come up behind it">
            <input type="checkbox" data-testid="arrange-together" checked={together} onChange={(e) => setTogether(e.target.checked)} style={{ accentColor: "var(--lb-accent)" }} />
            Keep as a group
          </label>
          <button className="lb-focus rounded-full border-none px-3 py-1.5 text-[12px]" style={{ background: "var(--lb-card)", color: "var(--lb-text)", cursor: "pointer" }} onClick={close}>
            Cancel
          </button>
          <button
            data-testid="arrange-apply"
            className="lb-focus flex items-center gap-1.5 rounded-full border-none px-4 py-1.5 text-[12.5px] font-semibold"
            style={{ background: "var(--lb-accent)", color: "#fff", opacity: count === 0 || busy ? 0.45 : 1, cursor: count === 0 || busy ? "default" : "pointer" }}
            disabled={count === 0 || busy}
            onClick={() => void apply()}
          >
            <Check size={14} /> Arrange {count > 0 ? count : ""}
          </button>
        </div>
      </div>
    </div>
  );
}
