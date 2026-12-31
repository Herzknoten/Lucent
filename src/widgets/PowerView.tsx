// The control center's « Power » slot (Richard, 2026-12-10: « the sixth slot … change both Windows power settings and
// also the Dell Optimizer settings »). The tile cycles Windows' power mode for the source the laptop is on (no admin);
// its page has the full Windows control and Dell Optimizer's thermal mode, sync, Dynamic Charge and Battery Extender.
// Dell's CLI needs administrator rights to read or change anything: each read or change is one UAC prompt, nothing
// is polled, and the last values read are kept here with their time.

import { Gauge, Shield } from "lucide-react";
import { useEffect, useState } from "react";
import { PanelHeader, PanelLinks, PanelRow, PanelSection } from "../components/ui";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState } from "../lib/hooks";
import type { PowerModeName, PowerModeState } from "../types/lucent";

export const POWER_MODE_SHORT: Record<PowerModeName | "unknown", string> = { efficiency: "Efficiency", balanced: "Balanced", performance: "Performance", unknown: "Custom" };
const POWER_MODE_LONG: Record<PowerModeName | "unknown", string> = { efficiency: "Best power efficiency", balanced: "Balanced", performance: "Best performance", unknown: "Custom" };
const ORDER: PowerModeName[] = ["efficiency", "balanced", "performance"];

const THERMAL = "SystemPowerConfiguration.ThermalMode";
const SYNC = "SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider";
const DYNAMIC = "DynamicCharge.State";
const EXTENDER = "BatteryExtender.State";
/** Every on/off setting the page can show: [Dell's name, label, hint]. Which ones appear is up to the PC. */
const DELL_SWITCHES: [string, string, string][] = [
  ["SystemPowerConfiguration.SyncThermalModeAndWindowsPowerSlider", "Sync with Windows power mode", "Dell's thermal mode follows the Windows power mode"],
  [DYNAMIC, "Dynamic Charge", "Dell adapts charging to how you use the laptop; it may hold the battery below 100%"],
  [EXTENDER, "Battery Extender", "On battery, Dell limits performance so the charge lasts longer"],
  ["DellOptimizerConfiguration.Suggestions", "Suggestions", "Recommendations shown on Dell Optimizer's home page"],
  ["DellOptimizerConfiguration.StickyBanners", "Sticky banners", "Messages shown inside Dell Optimizer's feature pages"],
  ["Toast.GlobalNotification", "Dell notifications", "Dell Optimizer's pop-up notifications"],
  ["Privacy.CameraPrivacyNotifications", "Camera privacy notices", "Dell's notice when the camera privacy state changes"],
  ["Privacy.MicPrivacyNotifications", "Microphone privacy notices", "Dell's notice when the microphone privacy state changes"],
  ["Privacy.SafeScreenPrivacyNotifications", "SafeScreen privacy notices", "Dell's notice when SafeScreen changes"],
];
const THERMAL_MODES = ["Optimized", "Cool", "Quiet", "Ultra"];
type DellCache = { values: Record<string, string>; at: number } | null;

export const currentMode = (m: PowerModeState | null) => (m ? (m.onAc ? m.ac : m.dc) : "unknown");

/** Windows' mode, loaded while `active`; `cycle` moves the current source's mode to the next one. */
const MODE_EVENT = "lb-power-mode";

/**
 * Windows' mode, loaded while `active`. A change shows at once (and is taken back if Windows refuses), and every
 * user of this hook hears of it: the tile and the page each hold one, and the tile used to show the old mode
 * until the flyout was opened again.
 */
export function usePowerMode(active: boolean) {
  const [mode, setMode] = useState<PowerModeState | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!active) return;
    let alive = true;
    void ipc.powerMode().then((m) => alive && setMode(m)).catch(() => undefined);
    const heard = (e: Event) => setMode((e as CustomEvent<PowerModeState>).detail);
    window.addEventListener(MODE_EVENT, heard);
    return () => {
      alive = false;
      window.removeEventListener(MODE_EVENT, heard);
    };
  }, [active]);
  const tell = (m: PowerModeState) => window.dispatchEvent(new CustomEvent(MODE_EVENT, { detail: m }));
  const set = (id: PowerModeName) => {
    const before = mode;
    if (before) tell({ ...before, [before.onAc ? "ac" : "dc"]: id });
    return ipc.setPowerMode(id).then(
      (m) => {
        tell(m);
        setError(null);
      },
      (e) => {
        if (before) tell(before);
        setError(errorMessage(e));
      },
    );
  };
  return { mode, set, error };
}

function ago(ms: number): string {
  const m = Math.round((Date.now() - ms) / 60_000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  if (m < 1440) return `${Math.round(m / 60)} h ago`;
  return `${Math.round(m / 1440)} d ago`;
}

function Segmented(props: { options: [string, string][]; value: string | undefined; onChange: (v: string) => void; disabled?: boolean; testId: string }) {
  return (
    <div className="flex gap-1" role="radiogroup" data-testid={props.testId}>
      {props.options.map(([id, label]) => {
        const active = props.value === id;
        return (
          <button
            key={id}
            role="radio"
            aria-checked={active}
            disabled={props.disabled}
            className="lb-focus flex-1 rounded-md border-none px-1.5 py-1 text-[11.5px] font-semibold disabled:opacity-50"
            style={{ background: active ? "var(--lb-accent)" : "var(--lb-card)", color: active ? "#fff" : "var(--lb-text)" }}
            onClick={() => !active && props.onChange(id)}
          >
            {label}
          </button>
        );
      })}
    </div>
  );
}

function Switch(props: { label: string; hint: string; on: boolean | undefined; disabled: boolean; onChange: (on: boolean) => void }) {
  return (
    <label className="flex cursor-pointer items-start justify-between gap-3 py-1 text-[12px]" title={props.hint}>
      <span className="min-w-0">
        <span className="flex items-center gap-1">
          {props.label}
          <Shield size={11} className="lb-faint" aria-label="needs administrator permission" />
        </span>
        <span className="block text-[10.5px] lb-faint">{props.hint}</span>
      </span>
      <input
        type="checkbox"
        className="mt-0.5"
        checked={props.on ?? false}
        disabled={props.disabled || props.on === undefined}
        onChange={(e) => props.onChange(e.target.checked)}
        style={{ accentColor: "var(--lb-accent)" }}
      />
    </label>
  );
}

export function PowerView({ onBack, open }: { onBack: () => void; open: boolean }) {
  const { mode, set, error } = usePowerMode(open);
  const [installed, setInstalled] = useState<boolean | null>(null);
  const [cache, setCache] = useLocalState<DellCache>("lucent.dell.settings", null);
  const [busy, setBusy] = useState<string | null>(null);
  const [dellError, setDellError] = useState<string | null>(null);
  const [helper, setHelper] = useState<boolean | null>(null);
  useEffect(() => {
    if (!open) return;
    void ipc.dellInstalled().then(setInstalled).catch(() => setInstalled(false));
    void ipc.dellHelper().then(setHelper).catch(() => setHelper(false));
  }, [open]);
  const toggleHelper = (on: boolean) => {
    setBusy("helper");
    setDellError(null);
    ipc
      .setDellHelper(on)
      .then(setHelper)
      .catch((e) => setDellError(errorMessage(e)))
      .finally(() => setBusy(null));
  };

  const now = currentMode(mode);
  const other = mode ? (mode.onAc ? mode.dc : mode.ac) : "unknown";
  const values = cache?.values ?? {};
  const synced = values[SYNC] === "True";

  const read = () => {
    setBusy("read");
    setDellError(null);
    ipc
      .dellSettings()
      .then((d) => setCache({ values: d.values, at: Date.now() }))
      .catch((e) => setDellError(errorMessage(e)))
      .finally(() => setBusy(null));
  };
  // With the helper a read costs no prompt: the values are fetched when the page opens and after a Windows mode
  // change (Dell moves its thermal mode with it while the two are synced), so the page never shows stale ones.
  const refresh = () => void ipc.dellSettings().then((d) => setCache({ values: d.values, at: Date.now() })).catch(() => undefined);
  useEffect(() => {
    if (open && installed && helper) refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, installed, helper]);
  const setWindows = (id: PowerModeName) =>
    void set(id).then(() => {
      if (installed && helper && synced) window.setTimeout(refresh, 1500);
    });
  const change = (name: string, value: string) => {
    setBusy(name);
    setDellError(null);
    ipc
      .setDellSetting(name, value)
      .then(() => setCache({ values: { ...values, [name]: value }, at: Date.now() }))
      .catch((e) => setDellError(errorMessage(e)))
      .finally(() => setBusy(null));
  };
  const bool = (name: string) => (values[name] === undefined ? undefined : values[name] === "True");
  // After a read, a setting Dell did not report does not exist on this PC and is not shown.
  const missing = (name: string) => cache !== null && values[name] === undefined;

  return (
    <div data-testid="power-view">
      <PanelHeader title="Power" value={POWER_MODE_SHORT[now]} sub={mode ? (mode.onAc ? "Plugged in" : "On battery") : undefined} onBack={onBack} />
      <PanelSection title="Windows power mode">
        <div className="mb-1 text-[11px] lb-muted">
          {mode ? (mode.onAc ? "Plugged in" : "On battery") : "…"}: for the source the laptop is on now{synced ? ". Dell's thermal mode follows it" : ""}
        </div>
        <Segmented testId="power-view-mode" options={ORDER.map((id) => [id, POWER_MODE_SHORT[id]])} value={now} onChange={(v) => setWindows(v as PowerModeName)} disabled={!mode} />
        {mode && <PanelRow label={mode.onAc ? "On battery" : "Plugged in"} value={POWER_MODE_LONG[other]} />}
        {mode?.onAc && mode.ac === "efficiency" && (
          <div className="mt-1 text-[11.5px]" style={{ color: "var(--lb-amber)" }}>
            Best power efficiency while plugged in slows the laptop down for no battery gain.
          </div>
        )}
        {error && <div className="mt-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
      </PanelSection>
      {installed && (
        <PanelSection title="Dell Optimizer">
          <div className="mb-1 flex items-center justify-between gap-2 text-[11px] lb-muted">
            <span>{cache ? `Read ${ago(cache.at)}` : "Not read yet"}.{helper ? "" : " Each read or change asks for administrator permission."}</span>
            <button className="lb-icon-btn lb-focus flex h-6 shrink-0 items-center gap-1 px-2 text-[11px] font-semibold" disabled={busy !== null} onClick={read} data-testid="dell-read">
              <Shield size={11} />
              {busy === "read" ? "Reading…" : "Read"}
            </button>
          </div>
          {cache !== null && !missing(THERMAL) && (
            <>
              <div className="mb-1 flex items-center gap-1 text-[12px]">
                Thermal mode
                <Shield size={11} className="lb-faint" aria-label="needs administrator permission" />
              </div>
              <Segmented testId="dell-thermal" options={THERMAL_MODES.map((m) => [m, m])} value={values[THERMAL]} onChange={(v) => change(THERMAL, v)} disabled={busy !== null} />
              {synced && <div className="mt-0.5 text-[10.5px] lb-faint">Follows the Windows power mode while « Sync with Windows » is on: a mode change there may set it again.</div>}
            </>
          )}
          {/* Only what this PC reports, once it was read: a switch for a setting Dell does not have here did nothing. */}
          <div className="mt-1.5" data-testid="dell-switches">
            {cache !== null &&
              DELL_SWITCHES.filter(([name]) => !missing(name)).map(([name, label, hint]) => (
                <Switch key={name} label={label} hint={hint} on={bool(name)} disabled={busy !== null} onChange={(on) => change(name, on ? "True" : "False")} />
              ))}
          </div>
          {dellError?.includes("older Herzbar") && (
            <button className="lb-icon-btn lb-focus mt-1 flex h-6 items-center gap-1 px-2 text-[11px] font-semibold" disabled={busy !== null} onClick={() => toggleHelper(true)} data-testid="dell-helper-update">
              <Shield size={11} />
              Update the helper
            </button>
          )}
          <div className="mt-1 border-t pt-1" style={{ borderColor: "var(--lb-track)" }}>
            <label className="flex cursor-pointer items-start justify-between gap-3 py-1 text-[12px]">
              <span className="min-w-0">
                <span className="flex items-center gap-1">
                  Change without asking each time
                  <Shield size={11} className="lb-faint" />
                </span>
                <span className="block text-[10.5px] lb-faint">
                  One administrator prompt now sets up a Windows task that can change only the Dell settings on this page. Turning it off removes it (one more prompt).
                </span>
              </span>
              <input type="checkbox" className="mt-0.5" checked={helper ?? false} disabled={busy !== null || helper === null} onChange={(e) => toggleHelper(e.target.checked)} style={{ accentColor: "var(--lb-accent)" }} />
            </label>
          </div>
          {busy && busy !== "read" && <div className="text-[11px] lb-muted">{helper && busy !== "helper" ? "Applying…" : "Waiting for administrator permission…"}</div>}
          {dellError && <div className="mt-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{dellError}</div>}
        </PanelSection>
      )}
      <PanelLinks
        links={[
          { label: "Power & battery", onClick: () => void ipc.openTarget("ms-settings:powersleep").catch(() => undefined) },
          ...(mode?.dellOptimizer ? [{ label: "Dell Optimizer", onClick: () => void ipc.openPath(mode.dellOptimizer!).catch(() => undefined) }] : []),
        ]}
      />
    </div>
  );
}

export { Gauge as PowerIcon };
