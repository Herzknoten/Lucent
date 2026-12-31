// System telemetry & quick toggles: Wi-Fi / Bluetooth / Hotspot / Focus (DND) pills, live
// sparklines for CPU, RAM, GPU, CPU temperature, network, battery, free storage, keyboard layout.
// Clicking a hardware tile opens the system monitor flyout: the last minute in charts, per-core
// load, the apps using the most memory, VRAM and every fixed drive.

import {
  ArrowDown,
  ArrowUp,
  BatteryFull,
  Bluetooth,
  Check,
  Cpu,
  Gpu,
  HardDrive,
  Keyboard,
  MemoryStick,
  Moon,
  RadioTower,
  Thermometer,
  EthernetPort,
  Flame,
  Wifi,
  WifiOff,
  type LucideIcon,
} from "lucide-react";
import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";
import { BluetoothView, WifiView } from "../components/SystemMenu";
import { BarReadout, RangePicker, useBarZone, PANEL_WIDTH, PanelGraph, AxisGraph, rangeStart, PanelHeader, PanelLinks, PanelMirrorGraph, PanelRow, PanelSection, Popover, ProgressBar, Sparkline, StableValue, WidgetCard, usageColor } from "../components/ui";
import { useI18n, type Translate, type TranslationKey } from "../i18n";
import { formatBytesPerSecond, formatGb, formatPercent } from "../lib/format";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { GRAPH_RANGES, patchSettings, useGpuDemand, useGraphRange, useMetricSeries, usePolled, usePreview, useSettings, useTelemetry } from "../lib/hooks";
import { batteryIconFor } from "../components/BatteryIcon";
import type { LayoutItem, BatteryDetails, KeyboardLayoutEntry, PowerModeName, PowerModeState, NetworkDetails, WifiNetwork, SystemDetails, TelemetrySample, TopProcesses, WidgetProps } from "../types/lucent";

// ---------------------------------------------------------------- quick toggles

function TogglePill(props: { icon: LucideIcon; label: string; on: boolean | null; busy: boolean; onClick: () => void; showLabel: boolean; title?: string; expanded?: boolean }) {
  const { icon: Icon, label, on, busy, onClick, showLabel } = props;
  const { t } = useI18n();
  const unavailable = on === null;
  const title = props.title ?? (unavailable ? t("toggle.unavailable", { label }) : on ? t("toggle.on", { label }) : t("toggle.off", { label }));
  return (
    <button
      className="lb-icon-btn lb-focus flex h-full min-w-0 flex-1 flex-col gap-0.5 rounded-[var(--lb-control-radius)]"
      title={title}
      aria-label={title}
      aria-expanded={props.expanded}
      disabled={unavailable || busy}
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      style={{
        background: on ? "var(--lb-accent)" : "transparent",
        color: on ? "#fff" : unavailable ? "var(--lb-faint)" : "var(--lb-text)",
        opacity: busy ? 0.6 : 1,
      }}
    >
      <Icon size={16} strokeWidth={2.2} />
      {showLabel && <span className="max-w-full truncate px-0.5" style={{ fontSize: "calc(var(--lb-small) - 1px)", lineHeight: 1.1 }}>{label}</span>}
    </button>
  );
}

export type RadioKey = "wifi" | "bluetooth" | "hotspot";

/** Radio states from telemetry with optimistic toggling (Quick Toggles widget + Windows-button menu). */
export function useRadios() {
  const telemetry = useTelemetry();
  const { t } = useI18n();
  const preview = usePreview();
  const [busy, setBusy] = useState<string | null>(null);
  // Positions set by a click, held until a sample agrees: the backend re-reads radios only every 5th
  // sample (10 s in eco mode), so a fixed 3 s hold bounced the switch back to the old state.
  const [optimistic, setOptimistic] = useState<Partial<Record<RadioKey, { on: boolean; at: number }>>>({});
  const last = telemetry[telemetry.length - 1];
  const radios = last?.radios ?? { wifi: null, bluetooth: null, hotspot: null };

  const state = (key: RadioKey) => optimistic[key]?.on ?? radios[key];
  const release = (keys: RadioKey[]) =>
    setOptimistic((o) => {
      const copy = { ...o };
      keys.forEach((k) => delete copy[k]);
      return copy;
    });

  // Telemetry is the source of truth again once it agrees, or after 15 s (Windows ignored the change).
  useEffect(() => {
    const settled = (Object.keys(optimistic) as RadioKey[]).filter((k) => radios[k] === optimistic[k]?.on || Date.now() - (optimistic[k]?.at ?? 0) > 15_000);
    if (settled.length > 0) release(settled);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `radios` is derived from `last`
  }, [last, optimistic]);

  const toggle = async (key: RadioKey) => {
    if (preview) return;
    const next = !state(key);
    setBusy(key);
    setOptimistic((o) => ({ ...o, [key]: { on: next, at: Date.now() } }));
    try {
      if (key === "hotspot") await ipc.setHotspot(next);
      else await ipc.setRadio(key, next);
    } catch (err) {
      release([key]);
      void ipc.pushToast({ id: `toggle-${key}`, kind: "system", title: t("toggle.failed", { label: t(`toggle.${key}`) }), subtitle: errorMessage(err) });
    } finally {
      setBusy(null);
    }
  };

  return { state, toggle, busy, last };
}

export function QuickTogglesWidget({ span }: WidgetProps) {
  const { t } = useI18n();
  const settings = useSettings();
  const preview = usePreview();
  const { state, toggle, busy, last } = useRadios();
  const cardRef = useRef<HTMLDivElement | null>(null);
  // Left click on Wi-Fi / Bluetooth opens its list (radio switch in the header), like Windows' quick settings.
  // `panel` outlives `open` so the list stays drawn while the flyout closes.
  const [panel, setPanel] = useState<"wifi" | "bluetooth">("wifi");
  const [open, setOpen] = useState(false);
  const show = (kind: "wifi" | "bluetooth") => {
    if (preview) return;
    setOpen((o) => !(o && panel === kind));
    setPanel(kind);
  };
  const openPage = (uri: string) => {
    setOpen(false);
    void ipc.openTarget(uri).catch(() => undefined);
  };
  const radio = (key: "wifi" | "bluetooth") => ({ on: state(key), busy: busy === key, onToggle: () => void toggle(key) });

  const showLabel = span === "3x1";
  // Network pill: icon + tooltip follow the active connection; the click opens the Wi-Fi list.
  const networkType = last?.networkType ?? "wifi";
  const adapter = last?.networkAdapter ?? null;
  const network =
    networkType === "ethernet"
      ? { icon: EthernetPort, label: adapter ?? "Ethernet", title: t("network.ethernet", { name: adapter ?? "Ethernet" }) }
      : networkType === "disconnected"
        ? { icon: WifiOff, label: t("toggle.wifi"), title: `${t("network.offline")} · ${state("wifi") ? t("toggle.on", { label: t("toggle.wifi") }) : t("toggle.off", { label: t("toggle.wifi") })}` }
        : { icon: Wifi, label: t("toggle.wifi"), title: adapter ? t("network.wifi", { name: adapter }) : undefined };
  return (
    <>
    <WidgetCard span={span} cardRef={cardRef} padded={false} className="gap-1 p-1">
      <TogglePill
        icon={network.icon}
        label={network.label}
        title={network.title}
        on={state("wifi")}
        busy={busy === "wifi"}
        onClick={() => show("wifi")}
        showLabel={showLabel}
        expanded={open && panel === "wifi"}
      />
      <TogglePill icon={Bluetooth} label={t("toggle.bluetooth")} on={state("bluetooth")} busy={busy === "bluetooth"} onClick={() => show("bluetooth")} showLabel={showLabel} expanded={open && panel === "bluetooth"} />
      <TogglePill icon={RadioTower} label={t("toggle.hotspot")} on={state("hotspot")} busy={busy === "hotspot"} onClick={() => void toggle("hotspot")} showLabel={showLabel} />
      <TogglePill
        icon={Moon}
        label={t("toggle.focus")}
        on={settings?.doNotDisturb ?? false}
        busy={false}
        showLabel={showLabel}
        onClick={() => !preview && void patchSettings((s) => ({ ...s, doNotDisturb: !s.doNotDisturb }))}
      />
    </WidgetCard>
    <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={320} testId="radio-flyout">
      {panel === "wifi" ? (
        <WifiView radioOn={state("wifi")} openPage={openPage} radio={radio("wifi")} />
      ) : (
        <BluetoothView radioOn={state("bluetooth")} openPage={openPage} radio={radio("bluetooth")} />
      )}
    </Popover>
    </>
  );
}

// ---------------------------------------------------------------- hardware metrics

interface MetricSpec {
  icon: LucideIcon;
  label: TranslationKey;
  color: string;
  value: (s: TelemetrySample) => number | null;
  format: (s: TelemetrySample, t: Translate) => ReactNode;
  max?: (s: TelemetrySample) => number;
}

/** Battery colour, as on the Windows taskbar: green only while charging, red when running low on
 *  battery, otherwise the plain text colour like every other tile (no colour means "nothing to see"). */
export function batteryColor(s: TelemetrySample | undefined): string {
  if (!s || s.batteryPercent === null) return "var(--lb-text)";
  if (s.charging) return "var(--lb-green)";
  return s.batteryPercent <= 15 ? "var(--lb-red)" : "var(--lb-text)";
}

/** The Network panel: a mirrored up/down graph of the last minute, live and peak rates, the Wi-Fi
 *  network (name, signal), the adapter's address and link speed, and Windows' own network controls. */
export function NetworkPanel({ history, open, onBack }: { history: TelemetrySample[]; open: boolean; onBack?: () => void }) {
  const [details, setDetails] = useState<NetworkDetails | null>(null);
  const [wifi, setWifi] = useState<WifiNetwork | null>(null);
  useEffect(() => {
    if (!open) return;
    let alive = true;
    void ipc.networkDetails().then((d) => alive && setDetails(d)).catch(() => undefined);
    void ipc
      .wifiNetworks(false)
      .then((list) => alive && setWifi(list.find((n) => n.connected) ?? null))
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [open]);
  const last = history[history.length - 1];
  const [range, setRange] = useGraphRange("network");
  const down = useMetricSeries("net_down", range, history.map((s) => s.netDownBps).slice(-60));
  const up = useMetricSeries("net_up", range, history.map((s) => s.netUpBps).slice(-60));
  const rangeCaption = GRAPH_RANGES.find((r) => r.value === range)?.caption ?? "";
  const kind = details?.kind ?? last?.networkType ?? "disconnected";
  const name = (kind === "wifi" ? wifi?.ssid : null) ?? last?.networkAdapter ?? details?.adapter ?? null;
  const speed = details?.linkMbps != null ? (details.linkMbps >= 1000 ? `${(details.linkMbps / 1000).toFixed(1)} Gbps` : `${Math.round(details.linkMbps)} Mbps`) : null;
  const open_ = (uri: string) => void ipc.openTarget(uri).catch(() => undefined);
  const bars = wifi ? Math.max(1, Math.ceil(wifi.signal / 25)) : 0;
  return (
    <div data-testid="network-panel">
      <PanelHeader
        title="Network"
        value={
          kind === "disconnected" ? (
            <span className="lb-muted font-normal">Offline</span>
          ) : (
            <span className="flex items-center gap-1.5 font-normal">
              {kind === "wifi" && (
                <span className="flex h-[11px] items-end gap-[2px]" aria-label={`Signal ${wifi?.signal ?? 0}%`} title={`Signal ${wifi?.signal ?? 0}%`}>
                  {[1, 2, 3, 4].map((b) => (
                    <span key={b} className="w-[3px] rounded-[1px]" style={{ height: `${b * 25}%`, background: b <= bars ? "var(--lb-text)" : "var(--lb-track)" }} />
                  ))}
                </span>
              )}
              <span className="max-w-[150px] truncate">{name ?? "Connected"}</span>
            </span>
          )
        }
        sub={[kind === "wifi" ? "Wi-Fi" : kind === "ethernet" ? "Ethernet" : "No connection", speed].filter(Boolean).join(" · ")}
        onBack={onBack}
      />
      <PanelSection>
        <div className="mb-1 flex items-center justify-between gap-2">
          <span className="text-[10.5px] font-semibold uppercase tracking-wide lb-faint">Traffic</span>
          <RangePicker value={range} onChange={setRange} testId="network-range" />
        </div>
        <PanelMirrorGraph down={down} up={up} title={`Download above the line, upload below, ${rangeCaption}`} />
        <div className="mt-1 grid grid-cols-2 gap-x-4">
          <PanelRow label={<span style={{ color: "var(--lb-accent)" }}>↓ Down</span>} value={last ? formatBytesPerSecond(last.netDownBps) : "–"} />
          <PanelRow label="↑ Up" value={last ? formatBytesPerSecond(last.netUpBps) : "–"} />
          <PanelRow label="Peak ↓" value={formatBytesPerSecond(Math.max(0, ...down))} />
          <PanelRow label="Peak ↑" value={formatBytesPerSecond(Math.max(0, ...up))} />
        </div>
      </PanelSection>
      {details && details.kind !== "disconnected" && (
        <PanelSection title="Connection">
          {details.ipv4 && <PanelRow label="IP address" value={details.ipv4} />}
          {details.gateway && <PanelRow label="Router" value={details.gateway} />}
          {details.adapter && <PanelRow label="Adapter" value={<span className="block max-w-[170px] truncate" title={details.description ?? undefined}>{details.adapter}</span>} />}
        </PanelSection>
      )}
      <PanelLinks
        links={[
          { label: "Windows Wi-Fi menu", onClick: () => open_("native-wifi") },
        ]}
      />
    </div>
  );
}

/** One wording for the battery state everywhere (panel header, control center): Windows' own. */
export function batteryState(percent: number | null, onAc: boolean, charging: boolean): string {
  if (onAc && (percent ?? 0) >= 100) return "Fully charged";
  if (charging) return "Charging";
  return onAc ? "Plugged in, not charging" : "On battery";
}

function duration(seconds: number): string {
  const m = Math.round(seconds / 60);
  return m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min` : `${m} min`;
}

const POWER_MODES: [PowerModeName, string][] = [
  ["efficiency", "Efficiency"],
  ["balanced", "Balanced"],
  ["performance", "Performance"],
];
const POWER_MODE_LABEL: Record<PowerModeName | "unknown", string> = { efficiency: "Best power efficiency", balanced: "Balanced", performance: "Best performance", unknown: "Custom" };

/** The Battery tile's panel: charge, state, time left, power, capacity and wear, a charge graph, the
 *  apps using the most CPU (Windows has no per-app energy API), and Windows' own power settings. */
/** Build 155 (Richard, 2026-12-15: accessories « emit their battery life … somewhere would be good »): the Bluetooth
 *  devices that report a battery to Windows, in the battery panel rather than on the bar. */
function AccessoryBatteries({ open }: { open: boolean }) {
  const [list, setList] = useState<{ name: string; battery: number; connected: boolean }[]>([]);
  useEffect(() => {
    if (!open) return;
    let live = true;
    const load = () =>
      void ipc
        .bluetoothDevices()
        .then((d) => live && setList(d.filter((x) => x.battery != null).map((x) => ({ name: x.name, battery: x.battery as number, connected: x.connected }))))
        .catch(() => undefined);
    load();
    const timer = window.setInterval(load, 60_000);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [open]);
  if (list.length === 0) return null;
  return (
    <PanelSection title="Accessories">
      <div data-testid="battery-accessories" className="flex flex-col gap-1.5">
        {list.map((a) => (
          <div key={a.name} className="flex items-center gap-2 text-[11.5px]" style={{ opacity: a.connected ? 1 : 0.6 }}>
            <span className="min-w-0 flex-1 truncate">{a.name}{a.connected ? "" : " (not connected, last known)"}</span>
            <span className="h-[4px] w-[64px] shrink-0 rounded-full" style={{ background: "var(--lb-track)" }}>
              <span className="block h-full rounded-full" style={{ width: `${a.battery}%`, background: a.battery <= 20 ? "var(--lb-red)" : "var(--lb-green)" }} />
            </span>
            <span className="w-9 shrink-0 text-end font-semibold tabular-nums" style={{ color: a.battery <= 20 ? "var(--lb-red)" : undefined }}>{a.battery}%</span>
          </div>
        ))}
      </div>
    </PanelSection>
  );
}

export function BatteryPanel({
  history,
  open,
  onBack,
  barOptions,
}: {
  history: TelemetrySample[];
  open: boolean;
  onBack?: () => void;
  /** The status button's "show % and curve on the bar" option, when the panel is opened from it. */
  barOptions?: { label: string; on: boolean; toggle: () => void }[];
}) {
  const [details, setDetails] = useState<BatteryDetails | null>(null);
  const [top, setTop] = useState<TopProcesses | null>(null);
  const [mode, setMode] = useState<PowerModeState | null>(null);
  const [modeError, setModeError] = useState<string | null>(null);
  useEffect(() => {
    if (!open) return;
    let alive = true;
    const load = () => {
      void ipc.batteryDetails().then((d) => alive && setDetails(d)).catch(() => undefined);
      void ipc.powerMode().then((m) => alive && setMode(m)).catch(() => undefined);
      void ipc.topProcesses().then((p) => alive && setTop(p)).catch(() => undefined);
    };
    load();
    const id = window.setInterval(load, 5_000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [open]);
  const last = history[history.length - 1];
  const percent = details?.percent ?? last?.batteryPercent ?? null;
  const charging = details?.charging ?? last?.charging ?? false;
  const onAc = details?.onAc ?? last?.onAc ?? charging;
  const state = batteryState(percent, onAc, charging);
  const left = details?.secondsLeft ?? null;
  const [range, setRange] = useGraphRange("battery");
  const values = useMetricSeries("battery", range, history.map((s) => s.batteryPercent).filter((v): v is number => v !== null));
  const rangeCaption = GRAPH_RANGES.find((r) => r.value === range)?.caption ?? "";
  const open_ = (uri: string) => void ipc.openTarget(uri).catch(() => undefined);
  return (
    <div data-testid="battery-panel">
      <PanelHeader title="Battery" value={percent === null ? "–" : `${percent}%`} sub={state} onBack={onBack} />
      <PanelSection>
        <div className="mb-1 flex items-center justify-between gap-2">
          <span className="text-[10.5px] font-semibold uppercase tracking-wide lb-faint">Charge</span>
          <RangePicker value={range} onChange={setRange} testId="battery-range" />
        </div>
        <PanelGraph values={values} max={100} color={batteryColor(last) === "var(--lb-text)" ? "var(--lb-accent)" : batteryColor(last)} caption={`Charge, ${rangeCaption}`} range={range} what="Battery charge, % of full" />
      </PanelSection>
      <AccessoryBatteries open={open} />
      {mode && (
        <PanelSection title="Power mode">
          <div className="mb-1 text-[11px] lb-muted">{mode.onAc ? "Plugged in" : "On battery"}: applies to the source the laptop is on now</div>
          <div className="lb-segmented flex gap-1" role="radiogroup" data-testid="power-mode">
            {POWER_MODES.map(([id, label]) => {
              const active = (mode.onAc ? mode.ac : mode.dc) === id;
              return (
                <button
                  key={id}
                  role="radio"
                  aria-checked={active}
                  className="lb-focus flex-1 rounded-md border-none px-1.5 py-1 text-[11.5px] font-semibold"
                  style={{ background: active ? "var(--lb-accent)" : "var(--lb-card)", color: active ? "#fff" : "var(--lb-text)" }}
                  onClick={() =>
                    ipc.setPowerMode(id).then(
                      (m) => {
                        setMode(m);
                        setModeError(null);
                      },
                      (e) => setModeError(errorMessage(e)),
                    )
                  }
                >
                  {label}
                </button>
              );
            })}
          </div>
          <PanelRow label={mode.onAc ? "On battery" : "Plugged in"} value={POWER_MODE_LABEL[mode.onAc ? mode.dc : mode.ac]} />
          {mode.onAc && mode.ac === "efficiency" && (
            <div className="mt-1 text-[11.5px]" style={{ color: "var(--lb-amber)" }}>
              Best power efficiency while plugged in slows the laptop down for no battery gain. Balanced or Best performance is the usual choice at the desk.
            </div>
          )}
          {modeError && <div className="mt-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{modeError}</div>}
        </PanelSection>
      )}
      <PanelSection title="Power">
        <PanelRow label="Power source" value={onAc ? "Mains (AC adapter)" : "Battery"} />
        {onAc && !charging && percent !== null && percent < 100 && (
          <PanelRow label="Charging" value="Paused at this level" title="Plugged in but not charging: a charge limit is holding it (Dell Optimizer or BIOS battery settings, or Windows' smart charging)" />
        )}
        {left !== null && <PanelRow label={charging ? "Time to full" : "Time to empty"} value={duration(left)} />}
        {details?.rateWatts != null && <PanelRow label={details.rateWatts > 0 ? "Charging at" : "Drawing"} value={`${Math.abs(details.rateWatts).toFixed(1)} W`} />}
        {details?.voltage != null && <PanelRow label="Voltage" value={`${details.voltage.toFixed(2)} V`} />}
      </PanelSection>
      {details && (details.fullMwh != null || details.cycleCount != null) && (
        <PanelSection title="Health">
          {details.healthPercent != null && <PanelRow label="Capacity vs design" value={`${details.healthPercent.toFixed(1)}%`} />}
          {details.fullMwh != null && (
            <PanelRow
              label="Full charge / design"
              value={details.designMwh != null ? `${(details.fullMwh / 1000).toFixed(1)} / ${(details.designMwh / 1000).toFixed(1)} Wh` : `${(details.fullMwh / 1000).toFixed(1)} Wh`}
            />
          )}
          {details.cycleCount != null && <PanelRow label="Cycle count" value={details.cycleCount} />}
          {details.chemistry && <PanelRow label="Chemistry" value={details.chemistry} />}
        </PanelSection>
      )}
      {top && top.cpu.length > 0 && (
        <PanelSection title="Using the most CPU">
          {top.cpu.slice(0, 3).map((p) => (
            <PanelRow key={p.name} label={p.name} value={`${p.percent.toFixed(1)}%`} />
          ))}
        </PanelSection>
      )}
      {barOptions && (
        <PanelSection>
          {barOptions.map((o) => (
            <label key={o.label} className="flex h-[22px] cursor-pointer items-center justify-between gap-3 text-[12px]" data-testid="battery-bar-option">
              <span className="lb-muted">{o.label}</span>
              <input type="checkbox" checked={o.on} onChange={o.toggle} style={{ accentColor: "var(--lb-accent)" }} />
            </label>
          ))}
        </PanelSection>
      )}
      <PanelLinks
        links={[
          { label: "Power settings", onClick: () => open_("ms-settings:powersleep") },
          ...(mode?.dellOptimizer ? [{ label: "Dell Optimizer", onClick: () => void ipc.openPath(mode.dellOptimizer!).catch(() => undefined) }] : []),
          { label: "Usage per app", onClick: () => open_("ms-settings:batterysaver-usagedetails") },
        ]}
      />
    </div>
  );
}

function batteryIcon(s: TelemetrySample): LucideIcon {
  return batteryIconFor(s.batteryPercent, !!s.charging, !!s.onAc && !s.charging);
}

/** Network tile: the connection it measures (Wi-Fi, Ethernet or offline), icon + tooltip. */
function networkStatus(s: TelemetrySample, t: Translate): { icon: LucideIcon; text: string } {
  const name = s.networkAdapter;
  if (s.networkType === "ethernet") return { icon: EthernetPort, text: t("network.ethernet", { name: name ?? "Ethernet" }) };
  if (s.networkType === "disconnected") return { icon: WifiOff, text: t("network.offline") };
  return { icon: Wifi, text: name ? t("network.wifi", { name }) : t("toggle.wifi") };
}

/** The widest reading each 1x1 capsule can show, so its value slot never grows (see `StableValue`). */
const WIDEST = { cpuPercent: 100, gpuPercent: 100, ramUsedGb: 88.8, cpuTempC: 100, netDownBps: 999.9 * 2 ** 20, netUpBps: 999.9 * 2 ** 20, batteryPercent: 100 } as TelemetrySample;

const METRICS: Record<string, MetricSpec> = {
  cpu: { icon: Cpu, label: "metric.cpu", color: "var(--lb-accent)", value: (s) => s.cpuPercent, format: (s) => formatPercent(s.cpuPercent), max: () => 100 },
  ram: {
    icon: MemoryStick,
    label: "metric.ram",
    color: "var(--lb-purple)",
    value: (s) => s.ramUsedGb,
    format: (s) => formatGb(Number(s.ramUsedGb.toFixed(1))),
    max: (s) => s.ramTotalGb,
  },
  gpu: {
    icon: Gpu,
    label: "metric.gpu",
    color: "var(--lb-green)",
    value: (s) => s.gpuPercent,
    format: (s) => (s.gpuPercent === null ? "–" : formatPercent(s.gpuPercent)),
    max: () => 100,
  },
  temp: {
    icon: Thermometer,
    label: "metric.temp",
    color: "var(--lb-amber)",
    value: (s) => s.cpuTempC,
    format: (s) => (s.cpuTempC === null ? "–" : `${Math.round(s.cpuTempC)}°C`),
  },
  network: {
    icon: ArrowDown,
    label: "metric.network",
    color: "var(--lb-green)",
    value: (s) => s.netDownBps,
    format: (s) => (
      <span className="flex flex-col leading-[1.05]" style={{ fontSize: "var(--lb-small)" }}>
        <span className="flex items-center gap-0.5">
          <ArrowDown size={9} />
          {formatBytesPerSecond(s.netDownBps)}
        </span>
        <span className="flex items-center gap-0.5 lb-muted">
          <ArrowUp size={9} />
          {formatBytesPerSecond(s.netUpBps)}
        </span>
      </span>
    ),
  },
  battery: {
    icon: BatteryFull,
    label: "metric.battery",
    color: "var(--lb-green)",
    value: (s) => s.batteryPercent,
    format: (s, t) => (s.batteryPercent === null ? t("metric.plugged") : formatPercent(s.batteryPercent)),
    max: () => 100,
  },
  storage: {
    icon: HardDrive,
    label: "metric.storage",
    color: "var(--lb-accent)",
    value: (s) => s.diskFreeGb,
    format: (s) => formatGb(s.diskFreeGb),
    max: (s) => s.diskTotalGb,
  },
};

const GIB = 1024 ** 3;

/** Flyout data, refreshed every 2 s while it is open. */
function useSystemDetails(open: boolean): SystemDetails | null {
  const [details, setDetails] = useState<SystemDetails | null>(null);
  useEffect(() => {
    if (!open) return;
    let alive = true;
    const load = () => void ipc.systemDetails().then((d) => alive && setDetails(d)).catch(() => undefined);
    load();
    const timer = window.setInterval(load, 2000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [open]);
  return details;
}

/** Plain text until warm, amber from `warm` °C, red from `hot` °C. */
function tempColor(c: number, warm: number, hot: number): string {
  return c >= hot ? "var(--lb-red)" : c >= warm ? "var(--lb-amber)" : "var(--lb-text)";
}

function MonitorBlock(props: { icon: LucideIcon; color: string; title: string; value: ReactNode; children: ReactNode; wide?: boolean }) {
  const { icon: Icon, color, title, value, children, wide } = props;
  return (
    <section className={`min-w-0 rounded-[8px] p-2.5 ${wide ? "col-span-2" : ""}`} style={{ background: "var(--lb-card)" }}>
      <header className="mb-1.5 flex items-center gap-1.5">
        <Icon size={13} strokeWidth={2.4} style={{ color }} className="shrink-0" />
        <span className="truncate text-[11.5px] font-semibold">{title}</span>
        <span className="ms-auto shrink-0 text-[11.5px] font-semibold tabular-nums">{value}</span>
      </header>
      {children}
    </section>
  );
}

/** One line of the sensors list. */
function SensorRow({ name, value, color, title }: { name: string; value: string; color?: string; title?: string }) {
  return (
    <li className="flex items-center gap-2 text-[11.5px]" title={title}>
      <span className="min-w-0 flex-1 truncate lb-muted">{name}</span>
      <span className="shrink-0 font-semibold tabular-nums" style={{ color }}>{value}</span>
    </li>
  );
}

/** « NVIDIA GeForce RTX 5070 Laptop GPU » → « RTX 5070 »: with two GPUs the full names hid which reading a row is. */
const shortGpu = (name: string) => name.replace(/\((R|TM)\)/gi, "").replace(/\b(NVIDIA|GeForce|Intel|AMD|Radeon|Laptop|GPU|Graphics)\b/gi, "").replace(/\s+/g, " ").trim() || name;

/** « Slowed by heat » (build 216): Windows itself is limiting the processor, which a high temperature alone does not say. */
function heatNote(last: TelemetrySample | undefined): string | null {
  if (last?.heatLimit == null) return null;
  return `Slowed by heat: Windows is holding the processor back${last.heatLimit > 0 ? ` (limit ${Math.round(last.heatLimit)}%)` : ""}`;
}

const CHART_W = 168;

/** « Libérer la RAM »: trims other apps' working sets (not the foreground app); shows what was freed. */
function ClearRamButton() {
  const { t } = useI18n();
  const [state, setState] = useState<"idle" | "busy" | number>("idle");
  useEffect(() => {
    if (typeof state !== "number") return;
    const timer = window.setTimeout(() => setState("idle"), 4000);
    return () => window.clearTimeout(timer);
  }, [state]);
  const run = () => {
    setState("busy");
    void ipc.clearRam().then((bytes) => setState(bytes), () => setState("idle"));
  };
  return (
    <button
      type="button"
      data-testid="clear-ram"
      disabled={state === "busy"}
      onClick={run}
      className="ms-auto shrink-0 rounded-[6px] px-2 py-0.5 text-[10.5px] font-semibold disabled:opacity-60"
      style={{ background: "var(--lb-track)", color: "var(--lb-text)" }}
      aria-live="polite"
    >
      {state === "busy" ? t("monitor.clearing") : typeof state === "number" ? t("monitor.cleared", { size: formatGb(state / GIB) }) : t("monitor.clearRam")}
    </button>
  );
}

/** « Moniteur système »: the last minute of telemetry plus a 2 s details snapshot. */
function SystemMonitorPanel({ history, open }: { history: TelemetrySample[]; open: boolean }) {
  const { t } = useI18n();
  useGpuDemand(open);
  const details = useSystemDetails(open);
  const last = history[history.length - 1];
  const series = (f: (s: TelemetrySample) => number | null) => history.map(f).filter((v): v is number => v !== null);
  // One range for the whole panel (and the CPU curve on the bar).
  const [range, setRange] = useGraphRange("monitor");
  const cpu = useMetricSeries("cpu", range, series((s) => s.cpuPercent));
  const ram = useMetricSeries("ram", range, series((s) => s.ramPercent));
  const gpu = useMetricSeries("gpu", range, series((s) => s.gpuPercent));
  const netDown = useMetricSeries("net_down", range, series((s) => s.netDownBps));
  const netUp = useMetricSeries("net_up", range, series((s) => s.netUpBps));
  if (!last) return <div className="py-6 text-center text-[12px] lb-muted">{t("common.loading")}</div>;
  const cores = details?.cores ?? [];
  const temps = details?.temps ?? [];
  const gpus = details?.gpus ?? [];
  const warmest = [...temps.map((z) => z.celsius), ...gpus.flatMap((g) => g.tempC ?? [])];
  const hottest = warmest.length > 0 ? Math.max(...warmest) : null;
  const gpuLoad = (g: (typeof gpus)[number]) => g.load ?? (last.gpuPercent === null ? null : gpus.length === 1 ? last.gpuPercent : 0);
  // Only what the PC reports (Richard, 2026-12-22: « hide the gpu and fan rows »; the XPS has no such sensor for
  // Windows, so there the block is gone and the GPU's load is in its own block below).
  const sensors = hottest !== null || gpus.some((g) => g.fanRpm !== null) || !!heatNote(last);
  const topMax = details?.topMemory[0]?.bytes ?? 1;
  return (
    <div data-testid="system-monitor">
      <div className="mb-2 flex items-baseline justify-between">
        <span className="font-semibold">{t("monitor.title")}</span>
        <RangePicker value={range} onChange={setRange} testId="monitor-range" />
      </div>
      <div className="grid grid-cols-2 gap-1.5">
        <MonitorBlock icon={Cpu} color="var(--lb-accent)" title={t("metric.cpu")} value={formatPercent(last.cpuPercent)}>
          <AxisGraph values={cpu} width={CHART_W} height={34} max={100} from={rangeStart(range)} />
          {cores.length > 0 && (
            <div className="mt-1.5 flex h-[22px] items-end gap-[2px]" role="img" aria-label={t("monitor.cores", { n: cores.length })} title={t("monitor.cores", { n: cores.length })}>
              {cores.map((c, i) => (
                <span key={i} className="min-w-[2px] flex-1 rounded-[2px]" style={{ height: `${Math.max(8, c)}%`, background: usageColor(c, "var(--lb-accent)") }} />
              ))}
            </div>
          )}
        </MonitorBlock>
        <MonitorBlock icon={MemoryStick} color="var(--lb-purple)" title={t("metric.ram")} value={`${formatGb(last.ramUsedGb)} / ${formatGb(last.ramTotalGb)}`}>
          <AxisGraph values={ram} width={CHART_W} height={34} color="var(--lb-purple)" max={100} from={rangeStart(range)} />
          <div className="mt-1.5 flex items-center gap-2 text-[10.5px] tabular-nums lb-faint">
            <span>{formatPercent(last.ramPercent)}</span>
            <ClearRamButton />
          </div>
        </MonitorBlock>
        {details && sensors && (
          <MonitorBlock icon={Thermometer} color="var(--lb-amber)" title="Temperatures and fans" value={hottest === null ? "" : `${Math.round(hottest)}°C`} wide>
            <ul className="grid grid-cols-2 gap-x-3 gap-y-1" data-testid="monitor-temps">
              {temps.map((z, i) => (
                <SensorRow key={`${z.name}-${i}`} name={z.name} value={`${Math.round(z.celsius)}°C`} color={tempColor(z.celsius, 80, 95)} />
              ))}
              {gpus.map((g, i) => (
                <Fragment key={`gpu-${i}`}>
                  {g.tempC !== null && <SensorRow name={gpus.length > 1 ? shortGpu(g.name) : "GPU"} title={g.name} value={`${Math.round(g.tempC)}°C`} color={tempColor(g.tempC, 80, 95)} />}
                  {gpuLoad(g) !== null && <SensorRow name={gpus.length > 1 ? `${shortGpu(g.name)} load` : "GPU load"} title={g.name} value={formatPercent(gpuLoad(g) ?? 0)} />}
                  {g.fanRpm !== null && <SensorRow name={gpus.length > 1 ? `${shortGpu(g.name)} fan` : "GPU fan"} title={g.name} value={g.fanRpm === 0 ? "stopped" : `${g.fanRpm.toLocaleString()} rpm`} />}
                </Fragment>
              ))}
            </ul>
            {heatNote(last) && (
              <div className="mt-1.5 flex items-center gap-1.5 text-[11.5px] font-semibold" style={{ color: "var(--lb-amber)" }} data-testid="monitor-heat">
                <Flame size={12} strokeWidth={2.6} className="shrink-0" />
                {heatNote(last)}
              </div>
            )}
          </MonitorBlock>
        )}
        {last.gpuPercent !== null && (
          <MonitorBlock icon={Gpu} color="var(--lb-green)" title={details?.gpuName ?? t("metric.gpu")} value={formatPercent(last.gpuPercent)}>
            <AxisGraph values={gpu} width={CHART_W} height={34} color="var(--lb-green)" max={100} from={rangeStart(range)} />
            {last.vramUsedGb !== null && last.vramTotalGb !== null && (
              <div className="mt-1.5">
                <ProgressBar value={(last.vramUsedGb / last.vramTotalGb) * 100} color="var(--lb-green)" height={4} />
                <div className="mt-1 text-[10.5px] tabular-nums lb-faint">{t("monitor.vram", { used: formatGb(last.vramUsedGb), total: formatGb(last.vramTotalGb) })}</div>
              </div>
            )}
          </MonitorBlock>
        )}
        <MonitorBlock
          icon={ArrowDown}
          color="var(--lb-green)"
          title={t("metric.network")}
          value=""
        >
          <Sparkline values={netDown} width={CHART_W} height={20} color="var(--lb-green)" />
          <div className="mt-1">
            <Sparkline values={netUp} width={CHART_W} height={14} color="var(--lb-accent)" />
          </div>
          <div className="mt-1.5 flex items-center gap-2 text-[10.5px] tabular-nums">
            <span className="flex items-center gap-0.5" style={{ color: "var(--lb-green)" }}><ArrowDown size={10} strokeWidth={2.6} />{formatBytesPerSecond(last.netDownBps)}</span>
            <span className="flex items-center gap-0.5" style={{ color: "var(--lb-accent)" }}><ArrowUp size={10} strokeWidth={2.6} />{formatBytesPerSecond(last.netUpBps)}</span>
          </div>
        </MonitorBlock>
        <MonitorBlock icon={MemoryStick} color="var(--lb-purple)" title={t("monitor.topApps")} value="" wide>
          {details ? (
            <ul className="flex flex-col gap-1">
              {details.topMemory.map((p) => (
                <li key={p.name} className="flex items-center gap-2 text-[11.5px]">
                  <span className="w-[120px] shrink-0 truncate" title={p.processes > 1 ? `${p.name} (${p.processes})` : p.name}>{p.name}</span>
                  <span className="h-[4px] min-w-0 flex-1 overflow-hidden rounded-full" style={{ background: "var(--lb-track)" }}>
                    <span className="block h-full rounded-full" style={{ width: `${(p.bytes / topMax) * 100}%`, background: "var(--lb-purple)" }} />
                  </span>
                  <span className="w-[56px] shrink-0 text-end tabular-nums lb-muted">{formatGb(p.bytes / GIB)}</span>
                </li>
              ))}
            </ul>
          ) : (
            <div className="text-[11px] lb-faint">{t("common.loading")}</div>
          )}
        </MonitorBlock>
        <MonitorBlock icon={HardDrive} color="var(--lb-accent)" title={t("monitor.disks")} value="" wide>
          <ul className="flex flex-col gap-1.5">
            {(details?.drives ?? [{ root: "", freeGb: last.diskFreeGb, totalGb: last.diskTotalGb }]).map((d) => {
              const used = d.totalGb > 0 ? 100 - (d.freeGb / d.totalGb) * 100 : 0;
              return (
                <li key={d.root || "system"} className="flex items-center gap-2 text-[11.5px]">
                  <span className="w-[22px] shrink-0 font-semibold">{d.root}</span>
                  <span className="min-w-0 flex-1">
                    <ProgressBar value={used} color={used > 90 ? "var(--lb-red)" : "var(--lb-accent)"} height={4} />
                  </span>
                  <span className="shrink-0 tabular-nums lb-muted">{t("storage.freeOf", { free: formatGb(d.freeGb), total: formatGb(d.totalGb) })}</span>
                  {"tempC" in d && d.tempC != null && <span className="w-[34px] shrink-0 text-right tabular-nums" style={{ color: tempColor(d.tempC, 55, 70) }}>{Math.round(d.tempC)}°C</span>}
                </li>
              );
            })}
          </ul>
        </MonitorBlock>
      </div>
    </div>
  );
}

/** What the CPU tile can show beside the processor (build 241; Richard, 2026-12-25: « it can also show memory or gpu or
 *  smth of my choice not only cpu »), in the order it shows them. */
export const CPU_EXTRAS = [
  { key: "ram", label: "Memory" },
  { key: "gpu", label: "GPU" },
  { key: "vram", label: "Video memory" },
  { key: "net", label: "Network speed" },
  { key: "disk", label: "Free disk space" },
] as const;

/** The readings picked for a CPU tile; memory and GPU until something is picked. */
export function cpuExtras(item: LayoutItem): string[] {
  const picked = item.rows ?? ["ram", "gpu"];
  return CPU_EXTRAS.map((e) => e.key).filter((k) => picked.includes(k));
}

/** One reading beside the CPU's: two short lines, as wide as its longest value. The GPU ones come with every tenth sample
 *  only, an average since the one before: asking for them each second is what the GPU tile does, and costs more. */
function CpuExtra({ kind, history }: { kind: string; history: TelemetrySample[] }) {
  const last = history[history.length - 1];
  const gpu = kind === "gpu" || kind === "vram" ? [...history].reverse().find((s) => s.gpuPercent !== null) : undefined;
  const line = (value: string, widest: string, high = false) => (
    <StableValue widest={widest} className="font-semibold" style={high ? { color: "var(--lb-amber)" } : undefined}>{value}</StableValue>
  );
  const [top, under] =
    kind === "ram" ? [line(last ? formatPercent(last.ramPercent) : "–", "100%", (last?.ramPercent ?? 0) >= 90), "Memory"]
    : kind === "gpu" ? [line(gpu ? formatPercent(gpu.gpuPercent!) : "–", "100%"), "GPU"]
    : kind === "vram" ? [line(gpu?.vramUsedGb != null ? formatGb(gpu.vramUsedGb) : "–", "99.9 GB"), "Video"]
    : kind === "disk" ? [line(last ? formatGb(last.diskFreeGb) : "–", "9,999 GB", !!last && last.diskTotalGb > 0 && last.diskFreeGb / last.diskTotalGb < 0.1), "free"]
    : [line(`↓ ${last ? formatBytesPerSecond(last.netDownBps) : "–"}`, "↓ 999.9 MB/s"), <StableValue key="up" widest="↑ 999.9 MB/s">{`↑ ${last ? formatBytesPerSecond(last.netUpBps) : "–"}`}</StableValue>];
  return (
    <span className="flex shrink-0 flex-col items-end border-l ps-2 text-[12px] leading-[1.2] tabular-nums" style={{ borderColor: "rgba(128,128,128,0.35)" }} data-testid={`cpu-extra-${kind}`}>
      {top}
      <span className="text-[11px] lb-muted">{under}</span>
    </span>
  );
}

function HardwareMetricWidget(props: WidgetProps & { metric: keyof typeof METRICS }) {
  const { instance, span, metric } = props;
  const spec = METRICS[metric];
  const { t } = useI18n();
  const preview = usePreview();
  const [open, setOpen] = useState(false);
  const cardRef = useRef<HTMLDivElement | null>(null);
  // Every hardware tile opens a panel: the battery its own, the others the system monitor.
  const hasFlyout = true;
  const toggle = hasFlyout && !preview ? () => setOpen((o) => !o) : undefined;
  const label = t(spec.label);
  useGpuDemand(metric === "gpu");
  const history = useTelemetry();
  const last = history[history.length - 1];
  const network = metric === "network" && last ? networkStatus(last, t) : null;
  const Icon = metric === "battery" && last ? batteryIcon(last) : network ? network.icon : spec.icon;
  const color = metric === "battery" ? batteryColor(last) : spec.color;
  const values = history.map(spec.value).filter((v): v is number => v !== null);
  const max = last && spec.max ? spec.max(last) : undefined;
  const zone = useBarZone();
  const heat = metric === "cpu" ? heatNote(last) : null;
  const cpuTemp = metric === "cpu" && last?.cpuTempC != null ? `${Math.round(last.cpuTempC)}°C` : null;
  const cpuTempShade = cpuTemp === null ? undefined : tempColor(last!.cpuTempC!, 80, 95);
  // The CPU tile's second line: its temperature, and the heat mark (a flame and words, never colour alone).
  const cpuLine = heat ? (
    <span className="inline-flex items-center gap-[3px]" data-testid="cpu-tile-heat" style={{ color: "var(--lb-amber)" }}>
      <Flame size={10} strokeWidth={2.8} className="shrink-0" />
      {span === "1x1" ? (cpuTemp ?? "slowed") : `Slowed by heat${cpuTemp ? ` · ${cpuTemp}` : ""}`}
    </span>
  ) : cpuTemp ? (
    <span data-testid="cpu-tile-temp" style={{ color: cpuTempShade === "var(--lb-text)" ? undefined : cpuTempShade }}>
      {span === "1x1" ? "" : `${label} · `}
      {cpuTemp}
    </span>
  ) : undefined;
  // The bar curve follows the range picked in its popup (the system monitor's, the battery or network panel's).
  const [barRange] = useGraphRange(metric === "battery" ? "battery" : metric === "network" ? "network" : "monitor");
  const historyName = HISTORY_NAME[metric];
  const stored = useMetricSeries(historyName ?? "cpu", historyName ? barRange : "minute", metric === "ram" ? history.map((s) => s.ramPercent) : values);
  const barCurve = historyName ? stored : values;
  const barMax = metric === "ram" ? 100 : max;
  const flyout = hasFlyout && (
    metric === "battery" ? (
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={PANEL_WIDTH} testId="battery-flyout">
        <BatteryPanel history={history} open={open} />
      </Popover>
    ) : metric === "network" ? (
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={PANEL_WIDTH} testId="network-flyout">
        <NetworkPanel history={history} open={open} />
      </Popover>
    ) : (
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={400} testId="system-monitor-flyout">
        <SystemMonitorPanel history={history} open={open} />
      </Popover>
    )
  );

  // The CPU tile's other readings: none on the smallest, two in place of the graph on the middle one, all on the widest.
  const picked = metric === "cpu" ? cpuExtras(instance) : [];
  const extras = span === "1x1" ? [] : span === "2x1" ? picked.slice(0, 2) : picked;

  // Full-width bar, middle zone (iStat Menus style). The size decides how much (build 125; Richard, 2026-12-13: « 1x1
  // should be the one without the graph »): 1x1 = glyph + value, 2x1 = + the metric's name and a small live graph,
  // 3x1 = a wider graph with its peak and average. The bar picks the size by the room it has (lib/barFit.ts).
  if (zone === 2 && metric !== "network") {
    return (
      <>
        <WidgetCard span={span} cardRef={cardRef} onClick={toggle} className={toggle ? "cursor-pointer" : ""} title={heat ? `${label}\n${heat}` : label} hug>
          <div className="flex h-full items-center gap-2">
            <BarReadout
              icon={<Icon size={18} style={{ color }} />}
              // A fixed minimum width so 9% -> 10% does not shift the bar.
              value={<span className="inline-block min-w-[3.6ch]">{last ? spec.format(last, t) : "–"}</span>}
              label={cpuLine ?? (span === "1x1" ? undefined : label)}
              testId={`metric-bar-${metric}`}
            />
            {span !== "1x1" && !(span === "2x1" && extras.length > 0) && barCurve.length > 1 && (
              <span className="lb-keep-size shrink-0 opacity-90">
                <Sparkline values={barCurve.slice(span === "3x1" ? -180 : -90)} width={span === "3x1" ? 72 : 30} height={16} color={color} max={barMax} />
              </span>
            )}
            {extras.map((kind) => <CpuExtra key={kind} kind={kind} history={history} />)}
            {span === "3x1" && metric === "cpu" && extras.length === 0 && barCurve.length > 1 && (
              <span className="shrink-0 leading-tight tabular-nums lb-muted" style={{ fontSize: "var(--lb-small)" }} data-testid="cpu-tile-peak">
                {/* Longer ranges come as averages of minutes or hours: their highest is no peak. */}
                {barRange === "minute" && (
                  <>
                    <StableValue widest="peak 100%">{`peak ${formatPercent(Math.max(...barCurve))}`}</StableValue>
                    <br />
                  </>
                )}
                <StableValue widest="peak 100%">{`avg ${formatPercent(barCurve.reduce((a, b) => a + b, 0) / barCurve.length)}`}</StableValue>
              </span>
            )}
          </div>
        </WidgetCard>
        {flyout}
      </>
    );
  }

  if (metric === "storage" && last) {
    const usedPct = last.diskTotalGb > 0 ? 100 - (last.diskFreeGb / last.diskTotalGb) * 100 : 0;
    return (
      <>
      <WidgetCard span={span} cardRef={cardRef} onClick={toggle} className={toggle ? "cursor-pointer" : ""} title={`${label} · ${t("storage.freeOf", { free: formatGb(last.diskFreeGb), total: formatGb(last.diskTotalGb) })}`}>
        <div className="flex w-full min-w-0 items-center gap-2">
          <Icon size={16} className="shrink-0" style={{ color: spec.color }} />
          <div className="min-w-0 flex-1 leading-tight">
            <div className="truncate font-semibold tabular-nums">{spec.format(last, t)}</div>
            <div className="mt-1 h-[4px] w-full overflow-hidden rounded-full" style={{ background: "var(--lb-track)" }}>
              <div className="h-full rounded-full" style={{ width: `${usedPct}%`, background: usedPct > 90 ? "var(--lb-red)" : spec.color }} />
            </div>
          </div>
        </div>
      </WidgetCard>
      {flyout}
      </>
    );
  }

  return (
    <>
    <WidgetCard span={span} cardRef={cardRef} onClick={toggle} className={toggle ? "cursor-pointer" : ""} title={network ? `${label} · ${network.text}` : heat ? `${label}\n${heat}` : label} fit="value">
      <div className={`flex min-w-0 items-center gap-2 ${span === "1x1" ? "" : "w-full"}`}>
        <Icon size={16} className="shrink-0" style={{ color: last?.networkType === "disconnected" && network ? "var(--lb-red)" : color }} />
        <div className="min-w-0 leading-tight">
          <div className="truncate font-semibold tabular-nums">
            {span === "1x1" ? <StableValue widest={spec.format(WIDEST, t)}>{last ? spec.format(last, t) : "–"}</StableValue> : last ? spec.format(last, t) : "–"}
          </div>
          {/* 1x1 capsules hug icon + value; the label stays in the tooltip. */}
          {metric !== "network" && span !== "1x1" && (
            <div className="lb-caption truncate lb-muted" style={{ fontSize: "var(--lb-small)" }}>
              {label}
            </div>
          )}
        </div>
        {span !== "1x1" && (
          <div className="lb-spark ms-auto shrink-0">
            <Sparkline values={values.slice(-40)} width={span === "3x1" ? 170 : 72} height={22} color={color} max={max} />
          </div>
        )}
      </div>
    </WidgetCard>
    {flyout}
    </>
  );
}

/** The history.rs metric behind each tile's curve (storage has none). RAM is kept as a percent. */
const HISTORY_NAME: Partial<Record<string, string>> = { cpu: "cpu", ram: "ram", gpu: "gpu", temp: "temp", network: "net_down", battery: "battery" };

export const CpuWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="cpu" />;
export const RamWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="ram" />;
export const GpuWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="gpu" />;
export const TempWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="temp" />;
export const NetworkWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="network" />;
export const BatteryWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="battery" />;
export const StorageWidget = (p: WidgetProps) => <HardwareMetricWidget {...p} metric="storage" />;

// ---------------------------------------------------------------- top apps (CPU / RAM)

const SAMPLE_TOP: TopProcesses = {
  cpu: [
    { name: "chrome", percent: 14.2, processes: 18 },
    { name: "Code", percent: 6.8, processes: 9 },
    { name: "Discord", percent: 2.1, processes: 4 },
  ],
  memory: [
    { name: "chrome", bytes: 2.4e9, processes: 18 },
    { name: "Code", bytes: 1.3e9, processes: 9 },
    { name: "Discord", bytes: 4.2e8, processes: 4 },
  ],
};

/** Top CPU and Top RAM tiles share one sample: each costs two `\Process(*)` reads half a second apart. */
let topShared: { at: number; sample: Promise<TopProcesses> } | null = null;
function loadTop(): Promise<TopProcesses> {
  const now = performance.now();
  if (!topShared || now - topShared.at > 2000) topShared = { at: now, sample: ipc.topProcesses() };
  return topShared.sample;
}

/** The flyout reads telemetry itself: a Top apps tile keeps the 1 Hz sampler running only while it is open. */
function LiveMonitorPanel({ open }: { open: boolean }) {
  const history = useTelemetry();
  // History older than a minute is from before the sampler last parked: not « the last minute ».
  const newest = history[history.length - 1]?.ts ?? 0;
  return <SystemMonitorPanel history={history.filter((s) => s.ts > newest - 60_000)} open={open} />;
}

/** « Top processeur » / « Top mémoire »: the heaviest apps inline (2 on 2x1, 3 on 3x1); click = system monitor. */
function TopAppsWidget({ span, kind }: WidgetProps & { kind: "cpu" | "ram" }) {
  const { t } = useI18n();
  const preview = usePreview();
  const [open, setOpen] = useState(false);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [live] = usePolled(loadTop, 3000, !preview);
  const top = preview ? SAMPLE_TOP : live;
  const rows = (kind === "cpu" ? top?.cpu.map((p) => ({ name: p.name, value: formatPercent(p.percent) })) : top?.memory.map((p) => ({ name: p.name, value: formatGb(p.bytes / GIB) }))) ?? [];
  const shown = rows.slice(0, span === "3x1" ? 3 : 2);
  const label = kind === "cpu" ? t("widget.top-cpu.name") : t("widget.top-ram.name");
  const Icon = kind === "cpu" ? Cpu : MemoryStick;
  const color = kind === "cpu" ? "var(--lb-accent)" : "var(--lb-purple)";
  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={rows.map((r) => `${r.name} ${r.value}`).join(" · ") || label} onClick={preview ? undefined : () => setOpen((o) => !o)} className="cursor-pointer">
        <div className="flex w-full min-w-0 items-center gap-2">
          <Icon size={16} strokeWidth={2.2} className="shrink-0" style={{ color }} />
          {shown.length === 0 ? (
            <span className="truncate lb-muted" style={{ fontSize: "var(--lb-small)" }}>{top ? label : t("common.loading")}</span>
          ) : (
            <div className="flex min-w-0 flex-1 flex-col leading-tight">
              {shown.slice(0, 2).map((r, i) => (
                <div key={r.name} className={`flex min-w-0 items-baseline gap-1.5 ${i === 0 ? "font-semibold" : "lb-muted"}`} style={i === 0 ? undefined : { fontSize: "var(--lb-small)" }}>
                  <span className="min-w-0 flex-1 truncate">{r.name}</span>
                  <span className="shrink-0 tabular-nums">{r.value}</span>
                </div>
              ))}
            </div>
          )}
          {shown[2] && (
            <div className="flex min-w-0 max-w-[40%] flex-col border-0 border-l border-solid ps-2 leading-tight lb-muted" style={{ borderColor: "rgb(255 255 255 / 0.12)", fontSize: "var(--lb-small)" }}>
              <span className="truncate">{shown[2].name}</span>
              <span className="tabular-nums">{shown[2].value}</span>
            </div>
          )}
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={400} testId="system-monitor-flyout">
        <LiveMonitorPanel open={open} />
      </Popover>
    </>
  );
}

export const TopCpuWidget = (p: WidgetProps) => <TopAppsWidget {...p} kind="cpu" />;
export const TopRamWidget = (p: WidgetProps) => <TopAppsWidget {...p} kind="ram" />;

/** Click: the installed keyboards, the foreground app's one checked; a pick switches to it. Never a one-click cycle: a
 *  stray click at the end of the bar switched the input language behind the user's back. */
let keyboardWatchers = 0;
/** The input language label, pushed by the backend the moment it changes (no telemetry sampler behind it). */
function useKeyboardLabel(preview: boolean): string {
  const [label, setLabel] = useState(preview ? "ENG" : "–");
  useEffect(() => {
    if (preview) return;
    let alive = true;
    void ipc
      .keyboardLabel()
      .then((l) => alive && setLabel(l))
      .catch(() => undefined);
    const off = subscribe("keyboard:layout", (l) => setLabel(l));
    if (keyboardWatchers++ === 0) void ipc.setKeyboardWatch(true).catch(() => undefined);
    return () => {
      alive = false;
      off();
      if (--keyboardWatchers === 0) void ipc.setKeyboardWatch(false).catch(() => undefined);
    };
  }, [preview]);
  return label;
}

export function KeyboardLayoutWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const { t } = useI18n();
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [layouts, setLayouts] = useState<KeyboardLayoutEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const layout = useKeyboardLabel(preview);
  useEffect(() => {
    if (!open) return;
    setError(null);
    ipc.keyboardLayouts().then(setLayouts).catch((e) => setError(errorMessage(e)));
  }, [open]);
  const pick = (l: KeyboardLayoutEntry) => {
    if (l.active) return setOpen(false);
    ipc
      .setKeyboardLayout(l.hkl)
      .then(() => setOpen(false))
      .catch((e) => setError(errorMessage(e)));
  };
  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={t("widget.keyboard.name")} onClick={() => !preview && setOpen((o) => !o)} className="cursor-pointer">
        <div className="flex w-full items-center justify-center gap-1.5">
          <Keyboard size={15} className="lb-caption lb-muted" />
          <span className="font-semibold tracking-wide">{layout}</span>
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={280} testId="keyboard-flyout">
        <div className="mb-1 font-semibold">{t("widget.keyboard.name")}</div>
        {error && <div className="mb-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
        {!layouts ? (
          <div className="px-1.5 py-4 text-center text-[12px] lb-muted">{t("common.loading")}</div>
        ) : (
          <div role="radiogroup" aria-label={t("widget.keyboard.name")}>
            {layouts.map((l) => (
              <button
                key={l.hkl}
                role="radio"
                aria-checked={l.active}
                data-testid="keyboard-layout"
                className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-1.5 text-start"
                style={{ color: "var(--lb-text)" }}
                onClick={() => pick(l)}
              >
                <span className="w-8 shrink-0 text-[11px] font-semibold tracking-wide" style={{ color: l.active ? "var(--lb-accent)" : "var(--lb-muted)" }}>
                  {l.code}
                </span>
                <span className="min-w-0 flex-1 truncate text-[12.5px] font-semibold">{l.name}</span>
                {l.active && <Check size={15} strokeWidth={2.6} className="shrink-0" style={{ color: "var(--lb-accent)" }} />}
              </button>
            ))}
          </div>
        )}
      </Popover>
    </>
  );
}
