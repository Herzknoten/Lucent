/**
 * « Audio & Video » page of the control center (the volume row's chevron). Richard, 2026-12-12: « OBS level of
 * control » in the taskbar panel. Audio tab: output device + master + balance, the microphone strip (device, gain,
 * mute, Listen), every app with its live meter, volume, mute and output routing, and Windows' call ducking.
 * Meters run only while the tab is open (`av:levels`, about 20 per second).
 */
import { AppWindow, ArrowLeft, Ear, Headset, Mic, MicOff, Phone, Settings, Volume2, VolumeX } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useI18n } from "../i18n";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import type { AvMixerState } from "../lib/ipc";
import { setAudio, useAudio, VolumeSlider } from "../widgets/VolumeWidget";
import { AppIcon } from "./AppIcon";
import { CameraCard, Displays } from "./AvVideoTab";
import { patchSettings, useSettings } from "../lib/hooks";
import { useBarContext } from "../lib/barContext";
import { EmptyNote, GhostButton, PanelCard, Select, SettingRow, Switch } from "./panelKit";
import { rangeStyle } from "./ui";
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

function Section({ title, children, right, icon }: { title: string; children: ReactNode; right?: ReactNode; icon?: ReactNode }) {
  return (
    <PanelCard title={title} actions={right} icon={icon}>
      {children}
    </PanelCard>
  );
}

function DeviceSelect({ value, options, onPick, label, testId }: { value: string; options: { id: string; name: string }[]; onPick: (id: string) => void; label: string; testId: string }) {
  return <Select wide testId={testId} label={label} value={value} options={options.map((o) => ({ value: o.id, label: o.name }))} onChange={onPick} />;
}


/** Build 156 (Richard, 2026-12-15: « video hidden inside the audio expand bar does not make sense »): three pages
 *  instead of one with tabs. Sound (the volume row's arrow), Screens (the brightness row's arrow), Camera (its own
 *  row). The one component keeps the shared plumbing; `page` picks what is shown. */
export type AvPage = "sound" | "screens" | "camera";
const PAGE: Record<AvPage, { title: string; settings: string; settingsLabel: string }> = {
  sound: { title: "Sound", settings: "ms-settings:sound", settingsLabel: "Windows sound settings" },
  screens: { title: "Screens", settings: "ms-settings:display", settingsLabel: "Windows display settings" },
  camera: { title: "Camera", settings: "ms-settings:privacy-webcam", settingsLabel: "Windows camera privacy settings" },
};

/** Screens page: the brightness and contrast of every screen, remembered per desk / away (build 152). */
function ScreenProfiles() {
  const context = useBarContext(useSettings()?.barContext);
  const [note, setNote] = useState<string | null>(null);
  const where = context === "desk" ? "desk" : "away";
  const run = (p: Promise<string>) => void p.then(setNote).catch((e) => setNote(errorMessage(e)));
  return (
    <PanelCard testId="av-profiles" title={`Remembered for ${where === "desk" ? "the desk" : "away"}`}>
      <div className="flex flex-wrap gap-1">
        <GhostButton testId="av-profile-save" onClick={() => run(ipc.monitorProfileSave(context).then((n) => `Remembered ${n} screen${n === 1 ? "" : "s"}`))}>
          Remember brightness and contrast
        </GhostButton>
        <GhostButton testId="av-profile-apply" onClick={() => run(ipc.monitorProfileApply(context).then(([set, saved]) => `${set} of ${saved} screens set`))}>
          Put them back
        </GhostButton>
      </div>
      <EmptyNote>{note ?? "Put back by itself when you dock or undock."}</EmptyNote>
    </PanelCard>
  );
}

/** Sound page: the microphone and speakers a call switches to (build 133; also in Settings). */
function CallDevicePicks({ mix }: { mix: AvMixerState }) {
  const s = useSettings();
  if (!s) return null;
  const pick = (label: string, list: AvMixerState["inputs"], value: string, set: (id: string) => void, testId: string) => {
    const options = [{ value: "", label: "Leave as it is" }, ...list.map((d) => ({ value: d.id, label: d.name || "Unknown device" }))];
    if (value && !list.some((d) => d.id === value)) options.push({ value, label: "Not connected now" });
    return <Select wide testId={testId} label={label} value={value} options={options} onChange={set} />;
  };
  return (
    <PanelCard title="During calls" icon={<Headset size={14} />}>
      <EmptyNote>When a call starts Herzbar switches to these, and back when it ends.</EmptyNote>
      {pick("Microphone", mix.inputs, s.callInput ?? "", (id) => void patchSettings((x) => ({ ...x, callInput: id })), "av-call-input")}
      {pick("Speakers or headset", mix.outputs, s.callOutput ?? "", (id) => void patchSettings((x) => ({ ...x, callOutput: id })), "av-call-output")}
    </PanelCard>
  );
}

export function AvPanel({ onBack, openPage, page = "sound" }: { onBack?: () => void; openPage: (uri: string) => void; page?: AvPage }) {
  const { t } = useI18n();
  const audio = useAudio();
  const [mix, setMix] = useState<AvMixerState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [readings, setReadings] = useState<Record<string, MeterReading>>({});
  const meter = useMeters();
  const tab: "audio" | "video" = page === "sound" ? "audio" : "video";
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
    // Also the bar's own output list (the volume flyout reads it): fresh when this page opens.
    void ipc.audioState().catch(() => undefined);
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
          <span className="truncate text-[12px] font-semibold">{PAGE[page].title}</span>
        </button>
        <button className="lb-icon-btn lb-focus h-7 w-7 shrink-0" title={PAGE[page].settingsLabel} aria-label={PAGE[page].settingsLabel} onClick={() => openPage(PAGE[page].settings)}>
          <Settings size={14} />
        </button>
      </div>
      {error && <div className="px-2.5 py-1 text-[11px]" style={{ color: "#f85149" }}>{error}</div>}
      {page === "camera" ? (
        <div data-testid="av-page-camera" className="flex max-h-[460px] flex-col gap-2 overflow-y-auto px-1.5 py-1">
          <CameraCard open cameraApp={cameraApp} openPage={openPage} title="Live picture" />
        </div>
      ) : page === "screens" ? (
        <div data-testid="av-page-screens" className="flex max-h-[460px] flex-col gap-2 overflow-y-auto px-1.5 py-1">
          <Displays open openPage={openPage} />
          <ScreenProfiles />
        </div>
      ) : (
      <div className="flex max-h-[420px] flex-col gap-2 overflow-y-auto px-1.5 pb-1">
        <Section title={t("volume.output")} icon={<Volume2 size={14} />}>
          <DeviceSelect testId="av-output" label={t("volume.output")} value={audio.deviceId} options={outputs.map((o) => ({ id: o.id, name: o.name || t("volume.unknownDevice") }))} onPick={(id) => act(ipc.audioSetDevice(id).then(setAudio))} />
          <div className="flex items-center gap-2">
            <button className="lb-icon-btn h-7 w-7 shrink-0" aria-label={audio.muted ? t("volume.unmute") : t("volume.mute")} onClick={() => act(ipc.audioSetMute(!audio.muted).then(setAudio))}>
              {audio.muted ? <VolumeX size={15} /> : <Volume2 size={15} />}
            </button>
            <div className="flex min-w-0 flex-1 flex-col gap-0.5">
              <VolumeSlider testId="av-master" feedback value={audio.muted ? 0 : audio.volume} label={t("volume.title")} onChange={(v) => act(ipc.audioSetVolume(v).then(setAudio))} onStep={(d) => act(ipc.audioStep(d).then(setAudio))} />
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
                style={rangeStyle(mix.balance, -100, 100)}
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
          <Section title={t("av.input")} icon={<Mic size={14} />}>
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
              <SettingRow label={<span className="flex items-center gap-1.5"><Ear size={12} className="lb-muted" />{t("av.listen")}</span>}>
                <Switch testId="av-listen" label={t("av.listen")} checked={mix.listen} onChange={(v) => act(ipc.avSetListen(v))} />
              </SettingRow>
            )}
          </Section>
        )}

        <Section title={t("volume.apps")} icon={<AppWindow size={14} />}>
          {mix && mix.apps.length === 0 && <EmptyNote>{t("volume.noApps")}</EmptyNote>}
          {mix?.apps.map((app) => (
            <div key={app.pid} data-testid="av-app" className="flex flex-col gap-0.5 rounded-lg px-1 py-1" style={{ opacity: app.active ? 1 : 0.75 }}>
              <div className="flex items-center gap-2">
                <span className="flex h-6 w-6 shrink-0 items-center justify-center">{app.isSystem ? <Volume2 size={16} className="lb-muted" /> : <AppIcon iconKey={app.iconKey} size={20} />}</span>
                <span className="min-w-0 flex-1 truncate text-[11.5px] font-medium">{app.isSystem ? t("volume.systemSounds") : app.name || app.exe}</span>
                {mix.routing && !app.isSystem && (
                  <Select
                    testId="av-route"
                    label={t("av.route")}
                    title={t("av.route")}
                    value={app.route ?? "__default"}
                    options={[{ value: "__default", label: t("av.routeDefault") }, ...outputs.map((o) => ({ value: o.id, label: o.name || t("volume.unknownDevice") }))]}
                    onChange={(id) => act(ipc.avSetAppRoute(app.pids, id === "__default" ? null : id))}
                  />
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
          <Section title={t("av.ducking")} icon={<Phone size={14} />}>
            <Select wide testId="av-ducking" label={t("av.ducking")} value={mix.ducking} options={[0, 1, 2, 3].map((n) => ({ value: n, label: t(`av.duck${n}` as "av.duck0") }))} onChange={(n) => act(ipc.avSetDucking(n))} />
            <GhostButton onClick={() => openPage("ms-settings:sound")}>
              <Settings size={12} />
              {t("av.effects")}
            </GhostButton>
          </Section>
        )}
        {mix && <CallDevicePicks mix={mix} />}
      </div>
      )}
    </div>
  );
}
