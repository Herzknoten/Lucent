/**
 * « Audio & Video » page, Video tab: the camera (picker, live preview, picture settings and Windows Studio
 * Effects, from what the camera itself reports) and the displays (projection mode, linked brightness and its
 * day / night schedule, then one card per monitor: brightness, contrast and input over DDC/CI, resolution,
 * refresh rate, rotation, HDR, main monitor, turn off). Display layout changes undo themselves after 15 s unless
 * kept. Build 109 (Richard, 2026-12-13: « ui is terrible for the newly made stuff »): rebuilt on panelKit.
 */
import { AlignVerticalJustifyCenter, Camera, CameraOff, Contrast, Info, Monitor as MonitorIcon, Moon, RotateCcw, Settings, Sun } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useI18n } from "../i18n";
import { errorMessage, ipc } from "../lib/ipc";
import { relation, settle } from "../lib/displayArrange";
import type { AlignPair, BrightnessSchedule, DisplayMonitor, DisplaysState, MonitorDetails } from "../lib/ipc";
import { Disclosure, Divider, EmptyNote, GhostButton, PanelCard, Segmented, Select, SettingRow, SliderRow, Switch } from "./panelKit";

const iconBtn = "lb-icon-btn lb-focus h-6 w-6";

function store(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* private storage: just not remembered */
  }
}
function recall(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

// ------------------------------------------------------------------------------------------------ camera

/** Numeric controls shown when the camera offers them, in this order. */
const RANGES = ["brightness", "contrast", "saturation", "sharpness", "exposureCompensation", "colorTemperature", "focusDistance", "zoom", "pan", "tilt"] as const;
/** Auto / manual pairs: the mode key and the numeric control it frees. */
const MODES: Record<string, string> = { exposureMode: "exposureCompensation", whiteBalanceMode: "colorTemperature", focusMode: "focusDistance" };
/** Windows Studio Effects as Chromium exposes them (only when the camera's driver offers them). */
const EFFECTS = ["backgroundBlur", "eyeGazeCorrection", "faceFraming"] as const;
const CAMERA_KEY = "lucent.camera.id";

type Caps = Record<string, unknown>;
type MediaRange = { min: number; max: number; step?: number };

/** Video inputs, listed on their own (a camera busy in another app still shows) and again on every plug / unplug. */
function useCameras(open: boolean): MediaDeviceInfo[] {
  const [cams, setCams] = useState<MediaDeviceInfo[]>([]);
  useEffect(() => {
    const md = navigator.mediaDevices;
    if (!open || !md?.enumerateDevices) return;
    let live = true;
    const list = () =>
      md
        .enumerateDevices()
        .then((all) => live && setCams(all.filter((d) => d.kind === "videoinput" && d.deviceId)))
        .catch(() => undefined);
    void list();
    md.addEventListener?.("devicechange", list);
    return () => {
      live = false;
      md.removeEventListener?.("devicechange", list);
    };
  }, [open]);
  return cams;
}

export function CameraCard({ open, cameraApp, openPage, title }: { open: boolean; cameraApp: string | null; openPage: (uri: string) => void; title?: string }) {
  const { t } = useI18n();
  const video = useRef<HTMLVideoElement | null>(null);
  const stream = useRef<MediaStream | null>(null);
  const cams = useCameras(open);
  const [chosen, setChosen] = useState<string>(() => recall(CAMERA_KEY) ?? "");
  // The remembered camera when it is plugged in, else whatever Windows gives first.
  const camId = cams.some((c) => c.deviceId === chosen) ? chosen : "";
  const [caps, setCaps] = useState<Caps>({});
  const [values, setValues] = useState<Caps>({});
  const [error, setError] = useState<string | null>(null);
  const [activeId, setActiveId] = useState("");

  useEffect(() => {
    if (!open) return;
    let stopped = false;
    const md = navigator.mediaDevices;
    if (!md?.getUserMedia) {
      setError(t("av.camNone"));
      return;
    }
    const constraints: MediaStreamConstraints = { video: { ...(camId ? { deviceId: { exact: camId } } : {}), width: { ideal: 640 }, height: { ideal: 360 }, pan: true, tilt: true, zoom: true } as MediaTrackConstraints };
    md.getUserMedia(constraints)
      .then((s) => {
        if (stopped) return s.getTracks().forEach((tr) => tr.stop());
        stream.current = s;
        if (video.current) video.current.srcObject = s;
        const track = s.getVideoTracks()[0];
        setCaps((track.getCapabilities?.() ?? {}) as Caps);
        setValues((track.getSettings?.() ?? {}) as Caps);
        setActiveId((track.getSettings?.().deviceId as string) ?? "");
        setError(null);
      })
      .catch((e) => !stopped && setError(e?.name === "NotFoundError" ? t("av.camNone") : e?.name === "NotReadableError" ? t("av.camBusy") : errorMessage(e)));
    return () => {
      stopped = true;
      stream.current?.getTracks().forEach((tr) => tr.stop());
      stream.current = null;
    };
  }, [open, camId, cams.length, t]);

  const apply = useCallback((key: string, value: unknown) => {
    const track = stream.current?.getVideoTracks()[0];
    if (!track) return;
    setValues((v) => ({ ...v, [key]: value }));
    track.applyConstraints({ advanced: [{ [key]: value } as MediaTrackConstraintSet] }).catch((e) => setError(errorMessage(e)));
  }, []);

  const range = (key: string) => caps[key] as MediaRange | undefined;
  const isRange = (key: string) => {
    const r = range(key);
    return !!r && typeof r.min === "number" && typeof r.max === "number" && r.max > r.min;
  };
  const effects = EFFECTS.filter((k) => Array.isArray(caps[k]) && (caps[k] as unknown[]).includes(true));
  const modes = Object.keys(MODES).filter((m) => Array.isArray(caps[m]) && (caps[m] as string[]).includes("manual") && (caps[m] as string[]).includes("continuous"));
  const ranges = RANGES.filter(isRange);

  return (
    <PanelCard
      testId="av-camera"
      icon={<Camera size={14} />}
      title={title ?? t("av.camera")}
      actions={
        <button className={iconBtn} title={t("av.camSettings")} aria-label={t("av.camSettings")} onClick={() => openPage("ms-settings:camera")}>
          <Settings size={13} />
        </button>
      }
    >
      {cams.length > 0 ? (
        <Select
          wide
          testId="av-camera-pick"
          label={t("av.camera")}
          value={camId || activeId || cams[0].deviceId}
          options={cams.map((c, i) => ({ value: c.deviceId, label: c.label || `${t("av.camera")} ${i + 1}` }))}
          onChange={(id) => {
            setChosen(id);
            store(CAMERA_KEY, id);
          }}
        />
      ) : null}
      <div className="relative overflow-hidden rounded-[10px]" style={{ background: "#000", aspectRatio: "16 / 9" }}>
        <video ref={video} data-testid="av-camera-preview" autoPlay muted playsInline className="h-full w-full object-cover" style={{ transform: "scaleX(-1)", opacity: error ? 0 : 1 }} />
        {error && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-1.5 px-4 text-center text-[11px] text-white/75">
            <CameraOff size={20} />
            {error}
          </div>
        )}
        {cameraApp && (
          <div className="absolute start-2 top-2 rounded-md px-1.5 py-0.5 text-[10px] font-semibold text-white" style={{ background: "rgba(0,0,0,.6)" }}>
            {t("av.camInUse", { app: cameraApp })}
          </div>
        )}
      </div>
      {effects.map((k) => (
        <SettingRow key={k} label={t(`av.fx.${k}` as "av.fx.backgroundBlur")}>
          <Switch testId={`av-fx-${k}`} label={t(`av.fx.${k}` as "av.fx.backgroundBlur")} checked={values[k] === true} onChange={(v) => apply(k, v)} />
        </SettingRow>
      ))}
      {(modes.length > 0 || ranges.length > 0) && (
        <Disclosure label={t("av.adjustments")} testId="av-cam-adjust">
          {modes.map((mode) => (
            <SettingRow key={mode} label={t(`av.cam.${mode}` as "av.cam.exposureMode")}>
              <Switch label={t(`av.cam.${mode}` as "av.cam.exposureMode")} checked={values[mode] !== "manual"} onChange={(auto) => apply(mode, auto ? "continuous" : "manual")} />
            </SettingRow>
          ))}
          {ranges.map((k) => {
            const r = range(k)!;
            const freedBy = Object.entries(MODES).find(([, v]) => v === k)?.[0];
            const locked = freedBy !== undefined && values[freedBy] !== "manual" && k !== "exposureCompensation";
            const v = Number(values[k] ?? r.min);
            return (
              <SliderRow
                key={k}
                testId={`av-cam-${k}`}
                label={t(`av.cam.${k}` as "av.cam.brightness")}
                min={r.min}
                max={r.max}
                step={r.step || (r.max - r.min) / 100}
                value={v}
                disabled={locked}
                format={(x) => `${Math.round(((x - r.min) / (r.max - r.min)) * 100)}%`}
                onChange={(x) => apply(k, x)}
              />
            );
          })}
        </Disclosure>
      )}
    </PanelCard>
  );
}

// ------------------------------------------------------------------------------------------------ displays

const TOPOLOGIES = ["internal", "clone", "extend", "external"] as const;
const LINK_KEY = "lucent.brightness.linked";

/** Contrast and input source of one external monitor (DDC/CI). Read once when shown: the bus is slow. */
function MonitorDdc({ id }: { id: string }) {
  const { t } = useI18n();
  const [d, setD] = useState<MonitorDetails | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    ipc.monitorDetails(id).then((x) => live && setD(x)).catch(() => live && setFailed(true));
    return () => {
      live = false;
    };
  }, [id]);
  const timer = useRef<number | undefined>(undefined);
  if (failed || (d && d.contrast == null && d.inputs.length < 2)) return <EmptyNote icon={<Info size={11} />}>{t("av.noDdc")}</EmptyNote>;
  if (!d) return <EmptyNote>{t("av.ddcReading")}</EmptyNote>;
  return (
    <>
      {d.contrast != null && (
        <SliderRow
          icon={<Contrast size={12} />}
          label={t("av.contrast")}
          value={d.contrast}
          onChange={(v) => {
            setD({ ...d, contrast: v });
            // The bus is slow: send the value once the slider rests.
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => void ipc.monitorSetContrast(id, v).catch(() => undefined), 150);
          }}
        />
      )}
      {d.inputs.length > 1 && (
        <SettingRow label={t("av.monitorInput")}>
          <Select
            testId="av-input"
            label={t("av.monitorInput")}
            title={t("av.inputHint")}
            value={d.input ?? ""}
            placeholder="–"
            options={d.inputs.map((i) => ({ value: i.code, label: i.name }))}
            onChange={(code) => {
              setD({ ...d, input: code });
              void ipc.monitorSetInput(id, code).catch(() => setFailed(true));
            }}
          />
        </SettingRow>
      )}
    </>
  );
}

/** Linked brightness and the day / night schedule, for every screen at once. */
function BrightnessCard({ linkable, linked, setLinked }: { linkable: boolean; linked: boolean; setLinked: (v: boolean) => void }) {
  const { t } = useI18n();
  const [s, setS] = useState<BrightnessSchedule | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    ipc.brightnessScheduleGet().then(setS).catch(() => undefined);
  }, []);
  const save = (next: BrightnessSchedule) => {
    setS(next);
    ipc
      .brightnessScheduleSet(next)
      .then((x) => (setS(x), setError(null)))
      .catch((e) => setError(errorMessage(e)));
  };
  const field = "lb-focus h-[26px] rounded-[7px] border-none px-2 text-[11.5px] tabular-nums";
  const fieldStyle = { background: "var(--lb-track)", color: "var(--lb-text)" } as const;
  return (
    <PanelCard testId="av-brightness-card" icon={<Sun size={14} />} title={t("av.brightness")}>
      {linkable && (
        <SettingRow label={t("av.linkBrightness")} hint={t("av.linkHint")}>
          <Switch testId="av-link-brightness" label={t("av.linkBrightness")} checked={linked} onChange={setLinked} />
        </SettingRow>
      )}
      {s && (
        <SettingRow label={t("av.schedule")} hint={t("av.scheduleHint")}>
          <Switch testId="av-schedule" label={t("av.schedule")} checked={s.on} onChange={(on) => save({ ...s, on })} />
        </SettingRow>
      )}
      {s?.on && (
        <div className="grid grid-cols-[auto_1fr_auto] items-center gap-x-2 gap-y-1.5 text-[11.5px]">
          {(["day", "night"] as const).map((k) => (
            <div key={k} className="contents">
              <span className="flex items-center gap-1.5 lb-muted">
                {k === "day" ? <Sun size={12} /> : <Moon size={12} />}
                {t(k === "day" ? "av.day" : "av.night")}
              </span>
              <input type="time" className={field} style={fieldStyle} value={k === "day" ? s.dayAt : s.nightAt} onChange={(e) => save(k === "day" ? { ...s, dayAt: e.target.value } : { ...s, nightAt: e.target.value })} />
              <span className="flex items-center gap-1">
                <input
                  type="number"
                  min={0}
                  max={100}
                  className={`${field} w-[54px] text-end`}
                  style={fieldStyle}
                  value={k === "day" ? s.day : s.night}
                  onChange={(e) => {
                    const v = Math.max(0, Math.min(100, Math.round(Number(e.target.value) || 0)));
                    save(k === "day" ? { ...s, day: v } : { ...s, night: v });
                  }}
                />
                <span className="lb-muted">%</span>
              </span>
            </div>
          ))}
        </div>
      )}
      {error && <EmptyNote>{error}</EmptyNote>}
    </PanelCard>
  );
}

/** Pairs of displays that share part of an edge: the main (or first) one stays, the other is the one that slides. */
export function adjacentPairs(monitors: DisplayMonitor[]): [DisplayMonitor, DisplayMonitor][] {
  const span = (a0: number, a1: number, b0: number, b1: number) => Math.min(a1, b1) - Math.max(a0, b0);
  const out: [DisplayMonitor, DisplayMonitor][] = [];
  for (let i = 0; i < monitors.length; i++) {
    for (let j = i + 1; j < monitors.length; j++) {
      const [a, b] = [monitors[i], monitors[j]];
      const rows = span(a.y, a.y + a.height, b.y, b.y + b.height) > 0;
      const cols = span(a.x, a.x + a.width, b.x, b.x + b.width) > 0;
      const touch = (rows && (b.x === a.x + a.width || b.x + b.width === a.x)) || (cols && (b.y === a.y + a.height || b.y + b.height === a.y));
      if (touch) out.push(b.primary ? [b, a] : [a, b]);
    }
  }
  return out;
}

/** « Line up displays » (after the Mac app Dispa): two guide lines at the shared edge, one per screen; he nudges the
 *  second until both look like one straight line across the bezels, and the second display is slid to match. */
function AlignCard({ state, busy, act }: { state: DisplaysState; busy: boolean; act: (p: Promise<unknown>) => void }) {
  const pairs = adjacentPairs(state.monitors);
  const [picked, setPicked] = useState<[string, string] | null>(null);
  const [pair, setPair] = useState<AlignPair | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const box = useRef<HTMLDivElement | null>(null);
  const layoutKey = state.monitors.map((m) => `${m.device}:${m.x},${m.y},${m.width},${m.height}`).join("|");
  useEffect(() => {
    void ipc.displayLayoutSaved().then(setSaved).catch(() => undefined);
  }, [layoutKey, state.pending]);
  // The lines never outlive the card.
  useEffect(() => () => void ipc.displayAlignGuidesHide().catch(() => undefined), []);

  const show = (a: string, b: string, markA: number | null, markB: number | null) =>
    ipc
      .displayAlignGuides(a, b, markA, markB)
      .then((p) => {
        setPair(p);
        setError(null);
      })
      .catch((e) => setError(errorMessage(e)));
  const start = (a: DisplayMonitor, b: DisplayMonitor) => {
    setPicked([a.device, b.device]);
    void show(a.device, b.device, null, null).then(() => box.current?.focus());
  };
  const stop = () => {
    setPicked(null);
    setPair(null);
    void ipc.displayAlignGuidesHide().catch(() => undefined);
  };
  const nudge = (by: number) => {
    if (picked && pair) void show(picked[0], picked[1], pair.markA, pair.markB + by);
  };
  // The handle on the second line was dragged and let go: the mark follows by that many px.
  const nudgeNow = useRef(nudge);
  nudgeNow.current = nudge;
  useEffect(() => {
    let off: (() => void) | undefined;
    let gone = false;
    void listen<number>("align:dragged", (e) => nudgeNow.current(Math.round(e.payload))).then((un) => (gone ? un() : (off = un)));
    return () => {
      gone = true;
      off?.();
    };
  }, []);
  const apply = () => {
    if (!picked || !pair) return;
    act(ipc.displayAlign(picked[0], picked[1], pair.markA, pair.markB));
    stop();
  };
  const onKey = (e: React.KeyboardEvent) => {
    const step = e.shiftKey ? 10 : 1;
    if (e.key === "ArrowUp" || e.key === "ArrowLeft") nudge(-step);
    else if (e.key === "ArrowDown" || e.key === "ArrowRight") nudge(step);
    else if (e.key === "Enter") apply();
    else if (e.key === "Escape") stop();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  if (pairs.length === 0) return null;
  const name = (device: string) => state.monitors.find((m) => m.device === device)?.name ?? device;
  return (
    <PanelCard testId="av-align" icon={<AlignVerticalJustifyCenter size={14} />} title="Line up displays" subtitle="Pointer crosses where the screens meet">
      {!picked && (
        <div className="flex flex-wrap gap-1">
          {pairs.map(([a, b]) => (
            <GhostButton key={`${a.device}|${b.device}`} testId="av-align-pair" disabled={busy || state.pending > 0} onClick={() => start(a, b)}>
              {a.name} ↔ {b.name}
            </GhostButton>
          ))}
          {saved && (
            <GhostButton testId="av-align-restore" tone="accent" disabled={busy || state.pending > 0} title="Put these displays back where you last kept them" onClick={() => act(ipc.displayLayoutRestore())}>
              <RotateCcw size={11} />
              Restore saved layout
            </GhostButton>
          )}
        </div>
      )}
      {picked && (
        <div ref={box} tabIndex={0} className="lb-focus flex flex-col gap-1.5 rounded-md outline-none" onKeyDown={onKey} onWheel={(e) => nudge(e.deltaY > 0 ? 1 : -1)} data-testid="av-align-box">
          <span className="text-[11px] leading-snug lb-muted">
            An amber line is on each screen at the edge they share. Move the one on {name(picked[1])} until both look like one straight line, then apply. Drag the square handle on that line, or use the arrow keys or scroll for 1 px (Shift 10 px).
          </span>
          {pair && <span className="text-[10.5px] tabular-nums lb-faint">{`Line at ${pair.markB} of ${pair.lenB} px`}</span>}
          <div className="flex flex-wrap items-center gap-1">
            {[-10, -1, 1, 10].map((by) => (
              <GhostButton key={by} disabled={!pair} onClick={() => nudge(by)}>
                {by > 0 ? `+${by}` : by}
              </GhostButton>
            ))}
            <span className="flex-1" />
            <GhostButton onClick={stop}>Cancel</GhostButton>
            <GhostButton tone="accent" testId="av-align-apply" disabled={!pair || busy} onClick={apply}>
              Apply
            </GhostButton>
          </div>
        </div>
      )}
      {error && <EmptyNote>{error}</EmptyNote>}
    </PanelCard>
  );
}

/**
 * « Arrange displays » (build 213; Richard, 2026-12-18: a Windows equivalent of Dispa inside Herzbar): the displays
 * as a diagram, each one dragged to where it really stands. A dragged display ends flush against a neighbour and
 * snaps into line when close (lib/displayArrange.ts); the arrow keys move the picked one a pixel at a time. Nothing
 * changes until « Apply », and the change is undone unless he keeps it, like every display change here.
 */
function ArrangeCard({ state, busy, act }: { state: DisplaysState; busy: boolean; act: (p: Promise<unknown>) => void }) {
  const real = state.monitors;
  const key = real.map((m) => `${m.device}:${m.x},${m.y},${m.width},${m.height}`).join("|");
  const [draft, setDraft] = useState<Record<string, { x: number; y: number }>>({});
  const [picked, setPicked] = useState<string | null>(null);
  const drag = useRef<{ device: string; px: number; py: number; x: number; y: number } | null>(null);
  // The displays changed under the diagram (applied, undone, plugged): start from what is there.
  useEffect(() => setDraft({}), [key]);

  const boxes = real.map((m) => ({ device: m.device, name: m.name, primary: m.primary, x: draft[m.device]?.x ?? m.x, y: draft[m.device]?.y ?? m.y, w: m.width, h: m.height }));
  const [minX, minY] = [Math.min(...boxes.map((b) => b.x)), Math.min(...boxes.map((b) => b.y))];
  const [maxX, maxY] = [Math.max(...boxes.map((b) => b.x + b.w)), Math.max(...boxes.map((b) => b.y + b.h))];
  const WIDTH = 296;
  const scale = Math.min(WIDTH / Math.max(1, maxX - minX), 150 / Math.max(1, maxY - minY));
  const others = (device: string) => boxes.filter((b) => b.device !== device);
  const place = (device: string, x: number, y: number, near: number) => {
    const me = boxes.find((b) => b.device === device);
    if (!me) return;
    const to = settle({ x, y, w: me.w, h: me.h }, others(device), near);
    setDraft((d) => ({ ...d, [device]: { x: to.x, y: to.y } }));
  };
  const moved = real.filter((m) => draft[m.device] && (draft[m.device].x !== m.x || draft[m.device].y !== m.y));
  const sel = boxes.find((b) => b.device === picked) ?? null;
  const onKey = (e: React.KeyboardEvent) => {
    if (!sel) return;
    const step = e.shiftKey ? 10 : 1;
    const by = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
    if (!by) return;
    e.preventDefault();
    // No snapping on the keys: a pixel is a pixel.
    place(sel.device, sel.x + by[0], sel.y + by[1], 0);
  };

  return (
    <PanelCard
      testId="av-arrange"
      icon={<MonitorIcon size={14} />}
      title="Arrange displays"
      actions={
        <>
          {moved.length > 0 && (
            <GhostButton onClick={() => setDraft({})} testId="av-arrange-reset">
              Reset
            </GhostButton>
          )}
          <GhostButton
            tone="accent"
            disabled={busy || moved.length === 0 || state.pending > 0}
            onClick={() => act(ipc.displayArrange(moved.map((m) => [m.device, draft[m.device].x, draft[m.device].y])))}
            testId="av-arrange-apply"
          >
            Apply
          </GhostButton>
        </>
      }
    >
      <div
        tabIndex={0}
        onKeyDown={onKey}
        className="lb-focus relative mx-auto mt-2 touch-none select-none rounded-md outline-none"
        style={{ width: (maxX - minX) * scale, height: (maxY - minY) * scale }}
        data-testid="av-arrange-map"
      >
        {boxes.map((b) => (
          <div
            key={b.device}
            data-testid="av-arrange-display"
            data-picked={picked === b.device ? "" : undefined}
            onPointerDown={(e) => {
              if (busy || state.pending > 0) return;
              e.currentTarget.setPointerCapture(e.pointerId);
              drag.current = { device: b.device, px: e.clientX, py: e.clientY, x: b.x, y: b.y };
              setPicked(b.device);
            }}
            onPointerMove={(e) => {
              const d = drag.current;
              if (!d || d.device !== b.device) return;
              // Close enough to a line to snap: 10 px on screen, whatever the diagram's scale.
              place(b.device, d.x + (e.clientX - d.px) / scale, d.y + (e.clientY - d.py) / scale, 10 / scale);
            }}
            onPointerUp={() => (drag.current = null)}
            onPointerCancel={() => (drag.current = null)}
            className="absolute flex cursor-grab flex-col items-center justify-center overflow-hidden rounded-[4px] text-center"
            style={{
              left: (b.x - minX) * scale,
              top: (b.y - minY) * scale,
              width: b.w * scale,
              height: b.h * scale,
              background: picked === b.device ? "color-mix(in srgb, var(--lb-accent) 30%, transparent)" : "var(--lb-card)",
              boxShadow: `inset 0 0 0 1px ${picked === b.device ? "var(--lb-accent)" : "var(--lb-card-border, rgba(255,255,255,0.25))"}`,
            }}
          >
            <span className="w-full truncate px-1 text-[10.5px] font-semibold leading-tight">{b.name}</span>
            <span className="text-[9.5px] leading-tight lb-ptext-2 tabular-nums">
              {b.w}×{b.h}
              {b.primary ? " · main" : ""}
            </span>
          </div>
        ))}
      </div>
      <div className="mt-1.5 text-[11px] lb-ptext-2" data-testid="av-arrange-caption">
        {sel
          ? `${sel.name}: ${relation(sel, others(sel.device))} · at ${sel.x}, ${sel.y}. Arrow keys move it 1 px (Shift: 10).`
          : "Drag a display to where it really stands. It snaps into line; nothing changes until Apply."}
      </div>
    </PanelCard>
  );
}

function MonitorCard({ m, state, busy, act, setBrightness }: { m: DisplayMonitor; state: DisplaysState; busy: boolean; act: (p: Promise<unknown>) => void; setBrightness: (m: DisplayMonitor, v: number) => void }) {
  const { t } = useI18n();
  const res = `${m.width}x${m.height}`;
  const resolutions = m.resolutions.some(([w, h]) => w === m.width && h === m.height) ? m.resolutions : [[m.width, m.height], ...m.resolutions];
  const many = state.monitors.length > 1;
  return (
    <PanelCard
      testId="av-monitor"
      icon={<MonitorIcon size={14} />}
      title={
        <span className="flex items-center gap-1.5">
          <span className="truncate">{m.name}</span>
          {m.primary && many && <span className="lb-chip">{t("av.main")}</span>}
        </span>
      }
      subtitle={`${m.width} × ${m.height} · ${m.refresh} Hz`}
      actions={
        many && (
          <>
            {!m.primary && (
              <GhostButton testId="av-make-main" disabled={busy} onClick={() => act(ipc.displaySetPrimary(m.device))}>
                {t("av.makeMain")}
              </GhostButton>
            )}
            <GhostButton testId="av-detach" disabled={busy} title={t("av.detachHint")} onClick={() => act(ipc.displayDetach(m.device))}>
              {t("av.detach")}
            </GhostButton>
          </>
        )
      }
    >
      {m.brightnessId && m.brightness != null ? (
        <SliderRow icon={<Sun size={12} />} testId="av-brightness" label={t("av.brightness")} value={m.brightness} onChange={(v) => setBrightness(m, v)} />
      ) : (
        <EmptyNote icon={<Info size={11} />}>{t("av.noBrightness")}</EmptyNote>
      )}
      {m.brightnessId?.startsWith("ddc:") && <MonitorDdc id={m.brightnessId} />}
      <Divider />
      <SettingRow label={t("av.resolution")}>
        <Select
          testId="av-resolution"
          label={t("av.resolution")}
          disabled={busy}
          value={res}
          options={resolutions.map(([w, h]) => ({ value: `${w}x${h}`, label: `${w} × ${h}` }))}
          onChange={(v) => {
            const [w, h] = v.split("x").map(Number);
            act(ipc.displaySetMode(m.device, w, h, 0));
          }}
        />
      </SettingRow>
      {m.refreshes.length > 1 && (
        <SettingRow label={t("av.refresh")}>
          <Select testId="av-refresh" label={t("av.refresh")} disabled={busy} value={m.refresh} options={m.refreshes.map((r) => ({ value: r, label: `${r} Hz` }))} onChange={(r) => act(ipc.displaySetMode(m.device, m.width, m.height, r))} />
        </SettingRow>
      )}
      <SettingRow label={t("av.rotation")}>
        <Select testId="av-rotation" label={t("av.rotation")} disabled={busy} value={m.orientation} options={[0, 1, 2, 3].map((o) => ({ value: o, label: t(`av.rot${o}` as "av.rot0") }))} onChange={(o) => act(ipc.displaySetOrientation(m.device, o))} />
      </SettingRow>
      {m.hdrSupported && (
        <SettingRow label="HDR">
          <Switch testId="av-hdr" label="HDR" checked={m.hdrOn} onChange={(v) => act(ipc.displaySetHdr(m.device, v))} />
        </SettingRow>
      )}
    </PanelCard>
  );
}

export function Displays({ open, openPage }: { open: boolean; openPage: (uri: string) => void }) {
  const { t } = useI18n();
  const [state, setState] = useState<DisplaysState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [linked, setLinkedState] = useState(() => recall(LINK_KEY) === "1");
  const setLinked = (v: boolean) => {
    setLinkedState(v);
    store(LINK_KEY, v ? "1" : "0");
  };

  const load = useCallback(() => {
    ipc
      .displaysState()
      .then(setState)
      .catch((e) => setError(errorMessage(e)));
  }, []);
  useEffect(() => {
    if (!open) return;
    load();
    const id = window.setInterval(load, 1000);
    return () => window.clearInterval(id);
  }, [open, load]);

  const act = (p: Promise<unknown>) => {
    setBusy(true);
    void p
      .then(() => setError(null))
      .catch((e) => setError(errorMessage(e)))
      .finally(() => {
        setBusy(false);
        load();
      });
  };

  const setBrightness = (m: DisplayMonitor, v: number) => {
    if (!state) return;
    // Linked: every screen follows (build 104).
    const follows = (x: DisplayMonitor) => x.device === m.device || (linked && !!x.brightnessId && x.brightness != null);
    setState({ ...state, monitors: state.monitors.map((x) => (follows(x) ? { ...x, brightness: v } : x)) });
    for (const x of state.monitors) if (follows(x) && x.brightnessId) void ipc.setBrightness(x.brightnessId, v).catch(() => undefined);
  };

  const header = (
    <PanelCard
      testId="av-displays"
      icon={<MonitorIcon size={14} />}
      title={t("av.displays")}
      actions={
        <>
          <button className={iconBtn} title={t("av.nightLight")} aria-label={t("av.nightLight")} onClick={() => openPage("ms-settings:nightlight")}>
            <Moon size={13} />
          </button>
          <button className={iconBtn} title={t("av.displaySettings")} aria-label={t("av.displaySettings")} onClick={() => openPage("ms-settings:display")}>
            <Settings size={13} />
          </button>
        </>
      }
    >
      {!state && <EmptyNote>{error ?? t("common.loading")}</EmptyNote>}
      {state && (state.monitors.length > 1 || state.topology === "clone") && (
        <Segmented
          label={t("av.projection")}
          testIdPrefix="av-topo-"
          columns={2}
          disabled={busy}
          value={(state.topology || "extend") as (typeof TOPOLOGIES)[number]}
          options={TOPOLOGIES.map((tp) => ({ value: tp, label: t(`av.topo.${tp}` as "av.topo.extend") }))}
          onChange={(tp) => act(ipc.displaySetTopology(tp))}
        />
      )}
      {error && state && <EmptyNote>{error}</EmptyNote>}
    </PanelCard>
  );

  return (
    <>
      {state && state.pending > 0 && (
        <section data-testid="av-display-pending" className="lb-pcard" data-tone="accent">
          <span className="text-[11.5px] font-semibold leading-snug">{t("av.keepDisplay", { n: String(state.pending) })}</span>
          <div className="flex justify-end gap-1">
            <GhostButton onClick={() => act(ipc.displayRevert())}>
              <RotateCcw size={11} />
              {t("av.revert")}
            </GhostButton>
            <GhostButton tone="accent" onClick={() => act(ipc.displayConfirm())}>
              {t("av.keep")}
            </GhostButton>
          </div>
        </section>
      )}
      {header}
      {state && state.monitors.some((m) => m.brightnessId) && <BrightnessCard linkable={state.monitors.filter((m) => m.brightnessId).length > 1} linked={linked} setLinked={setLinked} />}
      {state && state.monitors.length > 1 && <ArrangeCard state={state} busy={busy} act={act} />}
      {state && state.monitors.length > 1 && <AlignCard state={state} busy={busy} act={act} />}
      {state?.monitors.map((m) => <MonitorCard key={m.device} m={m} state={state} busy={busy} act={act} setBrightness={setBrightness} />)}
    </>
  );
}

export function AvVideoTab({ open, openPage, cameraApp }: { open: boolean; openPage: (uri: string) => void; cameraApp: string | null }) {
  return (
    <div className="flex flex-col gap-2 px-1.5 py-1">
      <CameraCard open={open} cameraApp={cameraApp} openPage={openPage} />
      <Displays open={open} openPage={openPage} />
    </div>
  );
}
