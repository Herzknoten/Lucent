/**
 * « Audio & Video » page, Video tab: the camera (live preview, picture controls and Windows Studio Effects, from
 * what the camera itself reports) and the displays (projection mode, main monitor, resolution, refresh rate,
 * rotation, HDR, brightness). Display layout changes undo themselves after 15 s unless kept.
 */
import { Camera, Monitor as MonitorIcon, Moon, RotateCcw, Settings } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useI18n } from "../i18n";
import { errorMessage, ipc } from "../lib/ipc";
import type { BrightnessSchedule, DisplaysState, MonitorDetails } from "../lib/ipc";

const selectClass = "lb-focus min-w-0 flex-1 truncate rounded-md border-none px-2 py-1 text-[11.5px]";
const selectStyle = { background: "var(--lb-track)", color: "var(--lb-text)" } as const;

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="flex items-center gap-2 text-[11px]">
      <span className="w-[96px] shrink-0 truncate lb-muted">{label}</span>
      {children}
    </label>
  );
}

function Toggle({ checked, onChange, testId, label }: { checked: boolean; onChange: (v: boolean) => void; testId?: string; label: string }) {
  return <input data-testid={testId} type="checkbox" aria-label={label} checked={checked} onChange={(e) => onChange(e.target.checked)} style={{ accentColor: "var(--lb-accent)" }} />;
}

// ------------------------------------------------------------------------------------------------ camera

/** Numeric controls shown when the camera offers them, in this order. */
const RANGES = ["brightness", "contrast", "saturation", "sharpness", "exposureCompensation", "colorTemperature", "focusDistance", "zoom", "pan", "tilt"] as const;
/** Auto / manual pairs: the mode key and the numeric control it frees. */
const MODES: Record<string, string> = { exposureMode: "exposureCompensation", whiteBalanceMode: "colorTemperature", focusMode: "focusDistance" };
/** Windows Studio Effects as Chromium exposes them (only when the camera's driver offers them). */
const EFFECTS = ["backgroundBlur", "eyeGazeCorrection", "faceFraming"] as const;

type Caps = Record<string, unknown>;
type MediaRange = { min: number; max: number; step?: number };

function CameraSection({ open, cameraApp }: { open: boolean; cameraApp: string | null }) {
  const { t } = useI18n();
  const video = useRef<HTMLVideoElement | null>(null);
  const stream = useRef<MediaStream | null>(null);
  const [cams, setCams] = useState<MediaDeviceInfo[]>([]);
  const [camId, setCamId] = useState<string>("");
  const [caps, setCaps] = useState<Caps>({});
  const [values, setValues] = useState<Caps>({});
  const [error, setError] = useState<string | null>(null);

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
      .then(async (s) => {
        if (stopped) return s.getTracks().forEach((tr) => tr.stop());
        stream.current = s;
        if (video.current) video.current.srcObject = s;
        const track = s.getVideoTracks()[0];
        setCaps((track.getCapabilities?.() ?? {}) as Caps);
        setValues((track.getSettings?.() ?? {}) as Caps);
        setError(null);
        const list = (await md.enumerateDevices()).filter((d) => d.kind === "videoinput");
        if (!stopped) setCams(list);
        if (!camId && track.getSettings().deviceId) setCamId(track.getSettings().deviceId as string);
      })
      .catch((e) => !stopped && setError(e?.name === "NotFoundError" ? t("av.camNone") : errorMessage(e)));
    return () => {
      stopped = true;
      stream.current?.getTracks().forEach((tr) => tr.stop());
      stream.current = null;
    };
  }, [open, camId, t]);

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

  return (
    <div className="flex flex-col gap-1.5" data-testid="av-camera">
      {cams.length > 1 && (
        <select data-testid="av-camera-pick" aria-label={t("av.camera")} className={selectClass} style={selectStyle} value={camId} onChange={(e) => setCamId(e.target.value)}>
          {cams.map((c, i) => (
            <option key={c.deviceId} value={c.deviceId}>
              {c.label || `${t("av.camera")} ${i + 1}`}
            </option>
          ))}
        </select>
      )}
      <div className="relative overflow-hidden rounded-lg" style={{ background: "#000", aspectRatio: "16 / 9" }}>
        <video ref={video} data-testid="av-camera-preview" autoPlay muted playsInline className="h-full w-full object-cover" style={{ transform: "scaleX(-1)" }} />
        {error && <div className="absolute inset-0 flex items-center justify-center px-3 text-center text-[11px] text-white/80">{error}</div>}
        {cameraApp && <div className="absolute start-1.5 top-1.5 rounded px-1.5 py-0.5 text-[10px] text-white" style={{ background: "rgba(0,0,0,.55)" }}>{t("av.camInUse", { app: cameraApp })}</div>}
      </div>
      {EFFECTS.filter((k) => Array.isArray(caps[k]) && (caps[k] as unknown[]).includes(true)).map((k) => (
        <Row key={k} label={t(`av.fx.${k}` as "av.fx.backgroundBlur")}>
          <span className="flex-1" />
          <Toggle testId={`av-fx-${k}`} label={t(`av.fx.${k}` as "av.fx.backgroundBlur")} checked={values[k] === true} onChange={(v) => apply(k, v)} />
        </Row>
      ))}
      {Object.entries(MODES)
        .filter(([mode]) => Array.isArray(caps[mode]) && (caps[mode] as string[]).includes("manual") && (caps[mode] as string[]).includes("continuous"))
        .map(([mode]) => (
          <Row key={mode} label={t(`av.cam.${mode}` as "av.cam.exposureMode")}>
            <span className="flex-1 text-[10.5px] lb-muted">{values[mode] === "manual" ? t("av.manual") : t("av.auto")}</span>
            <Toggle label={t(`av.cam.${mode}` as "av.cam.exposureMode")} checked={values[mode] !== "manual"} onChange={(auto) => apply(mode, auto ? "continuous" : "manual")} />
          </Row>
        ))}
      {RANGES.filter(isRange).map((k) => {
        const r = range(k)!;
        const freedBy = Object.entries(MODES).find(([, v]) => v === k)?.[0];
        const locked = freedBy !== undefined && values[freedBy] !== "manual" && k !== "exposureCompensation";
        return (
          <Row key={k} label={t(`av.cam.${k}` as "av.cam.brightness")}>
            <input
              type="range"
              data-testid={`av-cam-${k}`}
              min={r.min}
              max={r.max}
              step={r.step || (r.max - r.min) / 100}
              value={Number(values[k] ?? r.min)}
              disabled={locked}
              onChange={(e) => apply(k, Number(e.target.value))}
              className="lb-range min-w-0 flex-1"
              style={{ accentColor: "var(--lb-accent)", opacity: locked ? 0.45 : 1 }}
              aria-label={t(`av.cam.${k}` as "av.cam.brightness")}
            />
          </Row>
        );
      })}
    </div>
  );
}

// ------------------------------------------------------------------------------------------------ displays

const TOPOLOGIES = ["internal", "clone", "extend", "external"] as const;

const LINK_KEY = "lucent.brightness.linked";

/** Contrast and input source of one external monitor (DDC/CI). Read once when shown: the bus is slow. */
function MonitorDdc({ id }: { id: string }) {
  const { t } = useI18n();
  const [d, setD] = useState<MonitorDetails | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    ipc.monitorDetails(id).then((x) => live && setD(x)).catch((e) => live && setError(errorMessage(e)));
    return () => {
      live = false;
    };
  }, [id]);
  const timer = useRef<number | undefined>(undefined);
  if (error) return null;
  if (!d) return <div className="px-0.5 text-[10.5px] lb-muted">{t("av.ddcReading")}</div>;
  return (
    <>
      {d.contrast != null && (
        <Row label={t("av.contrast")}>
          <input
            type="range"
            min={0}
            max={100}
            value={d.contrast}
            className="lb-range min-w-0 flex-1"
            style={{ accentColor: "var(--lb-accent)" }}
            aria-label={t("av.contrast")}
            onChange={(e) => {
              const v = Number(e.target.value);
              setD({ ...d, contrast: v });
              // The bus is slow: send the value once the slider rests.
              window.clearTimeout(timer.current);
              timer.current = window.setTimeout(() => void ipc.monitorSetContrast(id, v).catch(() => undefined), 150);
            }}
          />
        </Row>
      )}
      {d.inputs.length > 1 && (
        <Row label={t("av.monitorInput")}>
          <select
            data-testid="av-input"
            className={selectClass}
            style={selectStyle}
            value={d.input ?? ""}
            title={t("av.inputHint")}
            onChange={(e) => {
              const code = Number(e.target.value);
              setD({ ...d, input: code });
              void ipc.monitorSetInput(id, code).catch((err) => setError(errorMessage(err)));
            }}
          >
            {d.input == null && <option value="">–</option>}
            {d.inputs.map((i) => (
              <option key={i.code} value={i.code}>
                {i.name}
              </option>
            ))}
          </select>
        </Row>
      )}
    </>
  );
}

/** Day / night brightness for every screen; applied only when the phase changes, so a manual change stays. */
function BrightnessScheduleRow() {
  const { t } = useI18n();
  const [s, setS] = useState<BrightnessSchedule | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    ipc.brightnessScheduleGet().then(setS).catch(() => undefined);
  }, []);
  if (!s) return null;
  const save = (next: BrightnessSchedule) => {
    setS(next);
    ipc
      .brightnessScheduleSet(next)
      .then((x) => (setS(x), setError(null)))
      .catch((e) => setError(errorMessage(e)));
  };
  const field = "lb-focus rounded-md border-none px-1.5 py-0.5 text-[11px]";
  return (
    <div className="flex flex-col gap-1 rounded-lg px-2 py-1.5" style={{ border: "1px solid var(--lb-track)" }}>
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate text-[11px] lb-muted">{t("av.schedule")}</span>
        <Toggle testId="av-schedule" label={t("av.schedule")} checked={s.on} onChange={(on) => save({ ...s, on })} />
      </div>
      {s.on && (
        <div className="grid grid-cols-[auto_1fr_auto] items-center gap-x-2 gap-y-1 text-[11px]">
          {(["day", "night"] as const).map((k) => (
            <div key={k} className="contents">
              <span className="lb-muted">{t(k === "day" ? "av.day" : "av.night")}</span>
              <input
                type="time"
                className={field}
                style={selectStyle}
                value={k === "day" ? s.dayAt : s.nightAt}
                onChange={(e) => save(k === "day" ? { ...s, dayAt: e.target.value } : { ...s, nightAt: e.target.value })}
              />
              <span className="flex items-center gap-1">
                <input
                  type="number"
                  min={0}
                  max={100}
                  className={`${field} w-[52px]`}
                  style={selectStyle}
                  value={k === "day" ? s.day : s.night}
                  onChange={(e) => {
                    const v = Math.max(0, Math.min(100, Math.round(Number(e.target.value) || 0)));
                    save(k === "day" ? { ...s, day: v } : { ...s, night: v });
                  }}
                />
                %
              </span>
            </div>
          ))}
        </div>
      )}
      {error && <div className="text-[10.5px]" style={{ color: "#f85149" }}>{error}</div>}
    </div>
  );
}

function DisplaysSection({ open }: { open: boolean }) {
  const { t } = useI18n();
  const [state, setState] = useState<DisplaysState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [linked, setLinked] = useState(() => {
    try {
      return localStorage.getItem(LINK_KEY) === "1";
    } catch {
      return false;
    }
  });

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

  if (!state) return <div className="px-1 py-3 text-[11px] lb-muted">{error ?? t("common.loading")}</div>;
  const multi = state.monitors.length > 1 || state.topology === "clone";

  return (
    <div className="flex flex-col gap-2" data-testid="av-displays">
      {state.pending > 0 && (
        <div data-testid="av-display-pending" className="flex items-center gap-2 rounded-lg px-2 py-1.5 text-[11px]" style={{ background: "var(--lb-track)" }}>
          <span className="flex-1">{t("av.keepDisplay", { n: String(state.pending) })}</span>
          <button className="lb-focus rounded-md border-none px-2 py-0.5 text-[11px] font-semibold" style={{ background: "var(--lb-accent)", color: "#fff" }} onClick={() => act(ipc.displayConfirm())}>
            {t("av.keep")}
          </button>
          <button className="lb-focus rounded-md border-none px-2 py-0.5 text-[11px]" style={selectStyle} onClick={() => act(ipc.displayRevert())}>
            <RotateCcw size={11} className="me-1 inline" />
            {t("av.revert")}
          </button>
        </div>
      )}
      {error && <div className="text-[11px]" style={{ color: "#f85149" }}>{error}</div>}
      {multi && (
        <div className="grid grid-cols-2 gap-1" role="radiogroup" aria-label={t("av.projection")}>
          {TOPOLOGIES.map((tp) => (
            <button
              key={tp}
              data-testid={`av-topo-${tp}`}
              role="radio"
              aria-checked={state.topology === tp}
              disabled={busy}
              className="lb-focus rounded-md border-none px-1 py-1 text-[10.5px] leading-tight"
              style={state.topology === tp ? { background: "var(--lb-accent)", color: "#fff" } : selectStyle}
              onClick={() => state.topology !== tp && act(ipc.displaySetTopology(tp))}
            >
              {t(`av.topo.${tp}` as "av.topo.extend")}
            </button>
          ))}
        </div>
      )}
      {state.monitors.filter((m) => m.brightnessId).length > 1 && (
        <Row label={t("av.linkBrightness")}>
          <span className="flex-1" />
          <Toggle
            testId="av-link-brightness"
            label={t("av.linkBrightness")}
            checked={linked}
            onChange={(v) => {
              setLinked(v);
              try {
                localStorage.setItem(LINK_KEY, v ? "1" : "0");
              } catch {
                /* storage unavailable */
              }
            }}
          />
        </Row>
      )}
      {state.monitors.some((m) => m.brightnessId) && <BrightnessScheduleRow />}
      {state.monitors.map((m) => {
        const res = `${m.width}x${m.height}`;
        return (
          <div key={m.device} data-testid="av-monitor" className="flex flex-col gap-1 rounded-lg px-2 py-1.5" style={{ border: "1px solid var(--lb-track)" }}>
            <div className="flex items-center gap-2">
              <MonitorIcon size={14} className="shrink-0 lb-muted" />
              <span className="min-w-0 flex-1 truncate text-[11.5px] font-semibold">{m.name}</span>
              {m.primary ? (
                <span className="rounded px-1.5 py-0.5 text-[9.5px] font-semibold" style={{ background: "var(--lb-track)" }}>
                  {t("av.main")}
                </span>
              ) : (
                state.monitors.length > 1 && (
                  <button data-testid="av-make-main" disabled={busy} className="lb-focus rounded-md border-none px-1.5 py-0.5 text-[10px]" style={selectStyle} onClick={() => act(ipc.displaySetPrimary(m.device))}>
                    {t("av.makeMain")}
                  </button>
                )
              )}
              {state.monitors.length > 1 && (
                <button
                  data-testid="av-detach"
                  disabled={busy}
                  className="lb-focus rounded-md border-none px-1.5 py-0.5 text-[10px]"
                  style={selectStyle}
                  title={t("av.detachHint")}
                  onClick={() => act(ipc.displayDetach(m.device))}
                >
                  {t("av.detach")}
                </button>
              )}
            </div>
            {m.brightnessId && m.brightness != null && (
              <Row label={t("av.brightness")}>
                <input
                  type="range"
                  min={0}
                  max={100}
                  value={m.brightness}
                  className="lb-range min-w-0 flex-1"
                  style={{ accentColor: "var(--lb-accent)" }}
                  aria-label={t("av.brightness")}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    // Linked: every screen follows (build 104).
                    const follows = (x: (typeof state.monitors)[number]) => x.device === m.device || (linked && !!x.brightnessId && x.brightness != null);
                    setState({ ...state, monitors: state.monitors.map((x) => (follows(x) ? { ...x, brightness: v } : x)) });
                    for (const x of state.monitors) if (follows(x) && x.brightnessId) void ipc.setBrightness(x.brightnessId, v).catch(() => undefined);
                  }}
                />
              </Row>
            )}
            {m.brightnessId?.startsWith("ddc:") && <MonitorDdc id={m.brightnessId} />}
            <Row label={t("av.resolution")}>
              <select
                data-testid="av-resolution"
                className={selectClass}
                style={selectStyle}
                disabled={busy}
                value={res}
                onChange={(e) => {
                  const [w, h] = e.target.value.split("x").map(Number);
                  act(ipc.displaySetMode(m.device, w, h, 0));
                }}
              >
                {(m.resolutions.some(([w, h]) => w === m.width && h === m.height) ? m.resolutions : [[m.width, m.height], ...m.resolutions]).map(([w, h]) => (
                  <option key={`${w}x${h}`} value={`${w}x${h}`}>
                    {w} × {h}
                  </option>
                ))}
              </select>
            </Row>
            {m.refreshes.length > 1 && (
              <Row label={t("av.refresh")}>
                <select data-testid="av-refresh" className={selectClass} style={selectStyle} disabled={busy} value={m.refresh} onChange={(e) => act(ipc.displaySetMode(m.device, m.width, m.height, Number(e.target.value)))}>
                  {m.refreshes.map((r) => (
                    <option key={r} value={r}>
                      {r} Hz
                    </option>
                  ))}
                </select>
              </Row>
            )}
            <Row label={t("av.rotation")}>
              <select data-testid="av-rotation" className={selectClass} style={selectStyle} disabled={busy} value={m.orientation} onChange={(e) => act(ipc.displaySetOrientation(m.device, Number(e.target.value)))}>
                {[0, 1, 2, 3].map((o) => (
                  <option key={o} value={o}>
                    {t(`av.rot${o}` as "av.rot0")}
                  </option>
                ))}
              </select>
            </Row>
            {m.hdrSupported && (
              <Row label="HDR">
                <span className="flex-1" />
                <Toggle testId="av-hdr" label="HDR" checked={m.hdrOn} onChange={(v) => act(ipc.displaySetHdr(m.device, v))} />
              </Row>
            )}
          </div>
        );
      })}
    </div>
  );
}

export function AvVideoTab({ open, openPage, cameraApp }: { open: boolean; openPage: (uri: string) => void; cameraApp: string | null }) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-2 px-1.5 py-1">
      <div className="flex items-center gap-2 text-[10.5px] font-semibold uppercase tracking-wide lb-muted">
        <Camera size={12} />
        <span className="flex-1">{t("av.camera")}</span>
        <button className="lb-icon-btn lb-focus h-6 w-6" title={t("av.camSettings")} aria-label={t("av.camSettings")} onClick={() => openPage("ms-settings:camera")}>
          <Settings size={12} />
        </button>
      </div>
      <CameraSection open={open} cameraApp={cameraApp} />
      <div className="mt-1 flex items-center gap-2 text-[10.5px] font-semibold uppercase tracking-wide lb-muted">
        <MonitorIcon size={12} />
        <span className="flex-1">{t("av.displays")}</span>
        <button className="lb-icon-btn lb-focus h-6 w-6" title={t("av.nightLight")} aria-label={t("av.nightLight")} onClick={() => openPage("ms-settings:nightlight")}>
          <Moon size={12} />
        </button>
        <button className="lb-icon-btn lb-focus h-6 w-6" title={t("av.displaySettings")} aria-label={t("av.displaySettings")} onClick={() => openPage("ms-settings:display")}>
          <Settings size={12} />
        </button>
      </div>
      <DisplaysSection open={open} />
    </div>
  );
}
