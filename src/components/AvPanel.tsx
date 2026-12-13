/**
 * « Audio & Video » page of the control center (the volume row's chevron). Richard, 2026-12-12: « OBS level of
 * control » in the taskbar panel. Audio tab: output device + master + balance, the microphone strip (device, gain,
 * mute, Listen), every app with its live meter, volume, mute and output routing, and Windows' call ducking.
 * Meters run only while the tab is open (`av:levels`, about 20 per second).
 */
import { ArrowLeft, Ear, Mic, MicOff, Settings, Volume2, VolumeX } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useI18n } from "../i18n";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import type { AvMixerState } from "../lib/ipc";
import { setAudio, useAudio, VolumeSlider } from "../widgets/VolumeWidget";
import { AppIcon } from "./AppIcon";
import { AvVideoTab } from "./AvVideoTab";
import { MeterProcessor, type MeterReading } from "../lib/meter";

const SILENT: MeterReading = { fill: 0, hold: 0, db: -60, floor: -60, open: false };

/** One meter per key (output, input, each app), kept across samples; the mic is gated (room noise), the rest not. */
function useMeters() {
  const procs = useRef(new Map<string, MeterProcessor>());
  return useCallback((key: string, peak: number, now: number, gate: boolean): MeterReading => {
    let p = procs.current.get(key);
    if (!p) procs.current.set(key, (p = new MeterProcessor(gate)));
    return p.push(peak, now);
  }, []);
}

function Meter({ reading, testId }: { reading: MeterReading; testId?: string }) {
  const { fill, hold } = reading;
  return (
    <div
      data-testid={testId}
      className="relative h-[3px] w-full overflow-hidden rounded-full"
      style={{ background: "var(--lb-track)" }}
      title={reading.db > -60 ? `${reading.db.toFixed(0)} dBFS` : undefined}
      aria-hidden
    >
      <div
        className="absolute inset-y-0 start-0 rounded-full"
        style={{
          width: `${fill * 100}%`,
          // green up to -20 dB, yellow to -9 dB, red above (OBS's zones), clipped to the filled width
          background: "linear-gradient(90deg, #3fb950 0%, #3fb950 66%, #d29922 66%, #d29922 85%, #f85149 85%)",
          backgroundSize: `${fill > 0 ? 100 / fill : 100}% 100%`,
        }}
      />
      {hold > 0 && <div className="absolute inset-y-0 w-[2px] rounded-full" style={{ insetInlineStart: `calc(${hold * 100}% - 2px)`, background: hold > 0.85 ? "#f85149" : hold > 0.66 ? "#d29922" : "#3fb950" }} />}
    </div>
  );
}

function Section({ title, children, right }: { title: string; children: ReactNode; right?: ReactNode }) {
  return (
    <div className="flex flex-col gap-1 px-1.5 py-1">
      <div className="flex items-center gap-2">
        <span className="flex-1 text-[10.5px] font-semibold uppercase tracking-wide lb-muted">{title}</span>
        {right}
      </div>
      {children}
    </div>
  );
}

function DeviceSelect({ value, options, onPick, label, testId }: { value: string; options: { id: string; name: string }[]; onPick: (id: string) => void; label: string; testId: string }) {
  return (
    <select
      data-testid={testId}
      aria-label={label}
      className="lb-focus w-full truncate rounded-md border-none px-2 py-1 text-[11.5px]"
      style={{ background: "var(--lb-track)", color: "var(--lb-text)" }}
      value={value}
      onChange={(e) => onPick(e.target.value)}
    >
      {options.map((o) => (
        <option key={o.id} value={o.id}>
          {o.name}
        </option>
      ))}
    </select>
  );
}


export function AvPanel({ onBack, openPage }: { onBack?: () => void; openPage: (uri: string) => void }) {
  const { t } = useI18n();
  const audio = useAudio();
  const [mix, setMix] = useState<AvMixerState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [readings, setReadings] = useState<Record<string, MeterReading>>({});
  const meter = useMeters();
  const [tab, setTab] = useState<"audio" | "video">(() => {
    try {
      return localStorage.getItem("winglass.av.tab") === "video" ? "video" : "audio";
    } catch {
      return "audio";
    }
  });
  const pickTab = (next: "audio" | "video") => {
    setTab(next);
    try {
      localStorage.setItem("winglass.av.tab", next);
    } catch {
      /* private storage: the tab is just not remembered */
    }
  };
  const [cameraApp, setCameraApp] = useState<string | null>(null);
  useEffect(() => {
    void ipc
      .callState()
      .then((c) => setCameraApp(c.camera ? c.app : null))
      .catch(() => undefined);
    return subscribe("call:state", (c) => setCameraApp(c.camera ? c.app : null));
  }, []);
  const alive = useRef(true);
  const tabRef = useRef<"audio" | "video">("audio");

  const load = useCallback(() => {
    ipc
      .avMixerState()
      .then((m) => alive.current && setMix(m))
      .catch((e) => alive.current && setError(errorMessage(e)));
  }, []);

  useEffect(() => {
    alive.current = true;
    load();
    const poll = window.setInterval(load, 3000);
    const offState = subscribe("audio:state", () => load());
    const offLevels = subscribe("av:levels", (l) => {
      const now = performance.now();
      const next: Record<string, MeterReading> = { output: meter("output", l.output, now, false), input: meter("input", l.input, now, true) };
      for (const [pid, peak] of Object.entries(l.apps)) next[`app:${pid}`] = meter(`app:${pid}`, peak, now, false);
      setReadings(next);
    });
    const beat = () => void ipc.avLevelsSubscribe(tabRef.current === "audio").catch(() => undefined);
    beat();
    const heartbeat = window.setInterval(beat, 3000);
    return () => {
      alive.current = false;
      window.clearInterval(poll);
      window.clearInterval(heartbeat);
      offState();
      offLevels();
      void ipc.avLevelsSubscribe(false).catch(() => undefined);
    };
  }, [load]);

  tabRef.current = tab;
  useEffect(() => void ipc.avLevelsSubscribe(tab === "audio").catch(() => undefined), [tab]);

  const act = (p: Promise<unknown>) =>
    void p
      .then(() => {
        setError(null);
        load();
      })
      .catch((e) => setError(errorMessage(e)));

  const outputs = mix?.outputs ?? audio.devices.map((d) => ({ id: d.id, name: d.name, isDefault: d.isDefault }));
  const inputs = mix?.inputs ?? [];
  const defaultInput = inputs.find((d) => d.isDefault)?.id ?? "";
  const readingOf = (pids: number[]) => pids.map((p) => readings[`app:${p}`]).filter(Boolean).sort((a, b) => b.fill - a.fill)[0] ?? SILENT;

  return (
    <div role="dialog" aria-label={t("av.title")} data-testid="av-panel" className="flex flex-col">
      <div className="flex items-center gap-1">
        <button data-testid="sub-back" className="lb-row lb-focus flex min-w-0 flex-1 items-center gap-2 rounded-lg border-none bg-transparent px-2 py-1.5 text-start" onClick={onBack} autoFocus>
          <ArrowLeft size={15} className="rtl-flip shrink-0 lb-muted" />
          <span className="truncate text-[12px] font-semibold">{t("av.title")}</span>
        </button>
        <button className="lb-icon-btn lb-focus h-7 w-7 shrink-0" title={t("volume.soundSettings")} aria-label={t("volume.soundSettings")} onClick={() => openPage("ms-settings:sound")}>
          <Settings size={14} />
        </button>
      </div>
      <div className="mx-1.5 mb-1 mt-0.5 grid grid-cols-2 gap-1 rounded-lg p-0.5" role="tablist" style={{ background: "var(--lb-track)" }}>
        {(["audio", "video"] as const).map((k) => (
          <button
            key={k}
            role="tab"
            data-testid={`av-tab-${k}`}
            aria-selected={tab === k}
            className="lb-focus rounded-md border-none py-1 text-[11px] font-semibold"
            style={tab === k ? { background: "var(--lb-accent)", color: "#fff" } : { background: "transparent", color: "var(--lb-text)" }}
            onClick={() => pickTab(k)}
          >
            {t(k === "audio" ? "av.audio" : "av.video")}
          </button>
        ))}
      </div>
      {error && <div className="px-2.5 py-1 text-[11px]" style={{ color: "#f85149" }}>{error}</div>}
      {tab === "video" ? (
        <div className="flex max-h-[460px] flex-col overflow-y-auto pb-1">
          <AvVideoTab open openPage={openPage} cameraApp={cameraApp} />
        </div>
      ) : (
      <div className="flex max-h-[420px] flex-col gap-1 overflow-y-auto pb-1">
        <Section title={t("volume.output")}>
          <DeviceSelect testId="av-output" label={t("volume.output")} value={audio.deviceId} options={outputs.map((o) => ({ id: o.id, name: o.name || t("volume.unknownDevice") }))} onPick={(id) => act(ipc.audioSetDevice(id).then(setAudio))} />
          <div className="flex items-center gap-2">
            <button className="lb-icon-btn h-7 w-7 shrink-0" aria-label={audio.muted ? t("volume.unmute") : t("volume.mute")} onClick={() => act(ipc.audioSetMute(!audio.muted).then(setAudio))}>
              {audio.muted ? <VolumeX size={15} /> : <Volume2 size={15} />}
            </button>
            <div className="flex min-w-0 flex-1 flex-col gap-0.5">
              <VolumeSlider testId="av-master" value={audio.muted ? 0 : audio.volume} label={t("volume.title")} onChange={(v) => act(ipc.audioSetVolume(v).then(setAudio))} onStep={(d) => act(ipc.audioStep(d).then(setAudio))} />
              <Meter reading={readings.output ?? SILENT} testId="av-meter-output" />
            </div>
            <span className="w-8 shrink-0 text-end text-[11px] font-semibold tabular-nums">{audio.muted ? "0%" : `${audio.volume}%`}</span>
          </div>
          {mix?.balance != null && (
            <label className="flex items-center gap-2 text-[11px] lb-muted">
              <span className="w-[52px] shrink-0">{t("av.balance")}</span>
              <span className="text-[10px]">L</span>
              <input
                data-testid="av-balance"
                type="range"
                min={-100}
                max={100}
                step={5}
                value={mix.balance}
                className="lb-range min-w-0 flex-1"
                style={{ accentColor: "var(--lb-accent)" }}
                onChange={(e) => {
                  const b = Number(e.target.value);
                  setMix({ ...mix, balance: b });
                  act(ipc.avSetBalance(b));
                }}
                onDoubleClick={() => act(ipc.avSetBalance(0))}
                aria-label={t("av.balance")}
              />
              <span className="text-[10px]">R</span>
            </label>
          )}
        </Section>

        {inputs.length > 0 && mix && (
          <Section title={t("av.input")}>
            <DeviceSelect testId="av-input" label={t("av.input")} value={defaultInput} options={inputs.map((o) => ({ id: o.id, name: o.name || t("volume.unknownDevice") }))} onPick={(id) => act(ipc.avSetInputDevice(id))} />
            <div className="flex items-center gap-2">
              <button data-testid="av-input-mute" className="lb-icon-btn h-7 w-7 shrink-0" aria-label={mix.inputMuted ? t("volume.unmute") : t("volume.mute")} onClick={() => act(ipc.avSetInputMute(!mix.inputMuted))}>
                {mix.inputMuted ? <MicOff size={15} style={{ color: "#f85149" }} /> : <Mic size={15} />}
              </button>
              <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                <VolumeSlider
                  testId="av-input-volume"
                  value={mix.inputVolume}
                  label={t("av.input")}
                  onChange={(v) => {
                    setMix({ ...mix, inputVolume: v });
                    act(ipc.avSetInputVolume(v));
                  }}
                  onStep={(d) => act(ipc.avSetInputVolume(Math.min(100, Math.max(0, mix.inputVolume + d))))}
                />
                <Meter reading={mix.inputMuted ? SILENT : (readings.input ?? SILENT)} testId="av-meter-input" />
              </div>
              <span className="w-8 shrink-0 text-end text-[11px] font-semibold tabular-nums">{mix.inputVolume}%</span>
            </div>
            {mix.listen != null && (
              <label className="flex items-center gap-2 px-1 text-[11px]">
                <Ear size={13} className="shrink-0 lb-muted" />
                <span className="flex-1">{t("av.listen")}</span>
                <input data-testid="av-listen" type="checkbox" checked={mix.listen} onChange={(e) => act(ipc.avSetListen(e.target.checked))} style={{ accentColor: "var(--lb-accent)" }} />
              </label>
            )}
          </Section>
        )}

        <Section title={t("volume.apps")}>
          {mix && mix.apps.length === 0 && <div className="px-1 py-2 text-[11px] lb-muted">{t("volume.noApps")}</div>}
          {mix?.apps.map((app) => (
            <div key={app.pid} data-testid="av-app" className="flex flex-col gap-0.5 rounded-lg px-1 py-1" style={{ opacity: app.active ? 1 : 0.75 }}>
              <div className="flex items-center gap-2">
                <span className="flex h-6 w-6 shrink-0 items-center justify-center">{app.isSystem ? <Volume2 size={16} className="lb-muted" /> : <AppIcon iconKey={app.iconKey} size={20} />}</span>
                <span className="min-w-0 flex-1 truncate text-[11.5px] font-medium">{app.isSystem ? t("volume.systemSounds") : app.name || app.exe}</span>
                {mix.routing && !app.isSystem && (
                  <select
                    data-testid="av-route"
                    aria-label={t("av.route")}
                    title={t("av.route")}
                    className="lb-focus max-w-[120px] truncate rounded-md border-none px-1.5 py-0.5 text-[10.5px]"
                    style={{ background: "var(--lb-track)", color: "var(--lb-text)" }}
                    value={app.route ?? ""}
                    onChange={(e) => act(ipc.avSetAppRoute(app.pids, e.target.value || null))}
                  >
                    <option value="">{t("av.routeDefault")}</option>
                    {outputs.map((o) => (
                      <option key={o.id} value={o.id}>
                        {o.name || t("volume.unknownDevice")}
                      </option>
                    ))}
                  </select>
                )}
              </div>
              <div className="flex items-center gap-2">
                <button className="lb-icon-btn h-6 w-6 shrink-0" aria-label={app.muted ? t("volume.unmute") : t("volume.mute")} onClick={() => act(ipc.setAppMute(app.pid, !app.muted))}>
                  {app.muted ? <VolumeX size={13} /> : <Volume2 size={13} />}
                </button>
                <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <VolumeSlider testId="av-app-volume" value={app.muted ? 0 : app.volume} label={app.name || app.exe} onChange={(v) => act(ipc.setAppVolume(app.pid, v))} onStep={(d) => act(ipc.setAppVolume(app.pid, app.volume + d))} />
                  <Meter reading={app.muted ? SILENT : readingOf(app.pids)} />
                </div>
                <span className="w-8 shrink-0 text-end text-[10.5px] tabular-nums lb-muted">{app.muted ? "0%" : `${app.volume}%`}</span>
              </div>
            </div>
          ))}
        </Section>

        {mix && (
          <Section title={t("av.ducking")}>
            <select
              data-testid="av-ducking"
              aria-label={t("av.ducking")}
              className="lb-focus w-full rounded-md border-none px-2 py-1 text-[11.5px]"
              style={{ background: "var(--lb-track)", color: "var(--lb-text)" }}
              value={mix.ducking}
              onChange={(e) => act(ipc.avSetDucking(Number(e.target.value)))}
            >
              {[0, 1, 2, 3].map((n) => (
                <option key={n} value={n}>
                  {t(`av.duck${n}` as "av.duck0")}
                </option>
              ))}
            </select>
            <button className="lb-row lb-focus mt-0.5 flex items-center gap-2 rounded-lg border-none bg-transparent px-1 py-1 text-start text-[11px] lb-muted" onClick={() => openPage("ms-settings:sound")}>
              <Settings size={12} />
              <span>{t("av.effects")}</span>
            </button>
          </Section>
        )}
      </div>
      )}
    </div>
  );
}
