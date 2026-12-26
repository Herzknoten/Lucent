// « Status »: the network, volume and battery icons as ONE button at the right of the bar, as on the
// Windows 11 taskbar. Clicking it opens a control center in the same spirit as Windows' Quick
// Settings: Wi-Fi / Bluetooth / Hotspot / Focus / Keep awake / Power mode tiles (a tile's chevron opens Herzbar's
// network or device list, captive-portal sign-in included), volume and brightness sliders, the battery
// level, and a way into Windows' own Quick Settings and Settings.

import { RefreshCw, Bluetooth, ChevronRight, Coffee, EthernetPort, Moon, RadioTower, Camera, Settings2, SlidersHorizontal, SunMedium, Wifi, WifiOff, type LucideIcon } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { BluetoothView, SignInNotice, WifiView } from "../components/SystemMenu";
import { AvPanel, type AvPage } from "../components/AvPanel";
import { Popover, Sparkline, useBarCompact, WidgetCard } from "../components/ui";
import { FlyoutPage } from "../lib/motion";
import { useI18n } from "../i18n";
import { ipc, subscribe } from "../lib/ipc";
import { patchSettings, useGraphRange, useLocalState, useMetricSeries, usePreview, useSettings, useTelemetry, useTelemetryFields } from "../lib/hooks";
import type { BrightnessDisplay, KeepAwakeState, TelemetrySample, WidgetProps } from "../types/lucent";
import { batteryIconFor } from "../components/BatteryIcon";
import { BatteryPanel, NetworkPanel, batteryState, useRadios } from "./SystemWidgets";
import { formatBytesPerSecond } from "../lib/format";
import { POWER_MODE_SHORT, PowerIcon, PowerView, currentMode, usePowerMode } from "./PowerView";
import { QuickHeadphones } from "./QuickHeadphones";
import { setAudio, useAudio, volumeLevel, VolumeGlyph, VolumeSlider } from "./VolumeWidget";

// Two separate bar options. 2.1.5-15 had one toggle for both: whoever turned it on keeps both on.
const LEGACY_DETAIL_KEY = "lucent.status.batteryDetail";
const BATTERY_PERCENT_KEY = "lucent.status.batteryPercent";
const BATTERY_CURVE_KEY = "lucent.status.batteryCurve";
function legacyDetail(): boolean {
  try {
    return window.localStorage.getItem(LEGACY_DETAIL_KEY) === "true";
  } catch {
    return false;
  }
}

function Tile(props: { icon: LucideIcon; label: string; sub?: string; on: boolean | null; busy?: boolean; onToggle: () => void; onMore?: () => void; testId: string }) {
  const { icon: Icon, on } = props;
  const active = on === true;
  return (
    <div
      data-testid={props.testId}
      className="lb-tile flex h-[52px] min-w-0 overflow-hidden"
      style={{ borderRadius: "var(--lb-control-radius)", background: active ? "var(--lb-accent)" : "rgb(255 255 255 / 0.07)", color: active ? "#fff" : "var(--lb-text)", opacity: on === null ? 0.45 : 1 }}
    >
      <button
        className="lb-focus flex min-w-0 flex-1 flex-col items-start justify-center gap-0.5 border-none bg-transparent px-2.5 text-start"
        style={{ color: "inherit" }}
        disabled={on === null || props.busy}
        aria-pressed={active}
        onClick={props.onToggle}
      >
        <Icon size={15} strokeWidth={2.1} />
        <span className="w-full truncate text-[11px] font-semibold leading-tight">{props.label}</span>
        {props.sub && <span className="w-full truncate text-[10px] leading-tight opacity-80">{props.sub}</span>}
      </button>
      {props.onMore && (
        <button
          className="lb-focus flex w-6 shrink-0 items-center justify-center border-none bg-transparent"
          style={{ color: "inherit", borderInlineStart: "1px solid rgb(255 255 255 / 0.12)" }}
          aria-label={`${props.label}: more`}
          onClick={props.onMore}
        >
          <ChevronRight size={13} />
        </button>
      )}
    </div>
  );
}

/** What the closed tile shows of a sample. */
const TILE_FIELDS = ["networkType", "networkAdapter", "netBlocked", "batteryPercent", "charging", "onAc"] as const;
/** How long the flyout's live part stays after closing: past useRadios' 15 s hold of a switch just clicked. */
const FLYOUT_KEEP_MS = 16_000;

/** The flyout and what it reads from every sample; mounted only around its use, so the closed tile renders on change. */
function LiveFlyout(props: {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  children: (radios: ReturnType<typeof useRadios>, history: TelemetrySample[]) => ReactNode;
}) {
  const radios = useRadios();
  const history = useTelemetry();
  // Mounted closed, opened before the first paint: Popover plays its opening on that change.
  const [shown, setShown] = useState(false);
  useLayoutEffect(() => setShown(props.open), [props.open]);
  return (
    <Popover anchor={props.anchor} open={shown} onClose={props.onClose} width={336} testId="control-center">
      {props.children(radios, history)}
    </Popover>
  );
}

/** The small charge curve on the bar; it follows the range picked in the battery panel. */
function BatteryCurve({ percent, charging }: { percent: number; charging: boolean }) {
  const history = useTelemetry();
  const [range] = useGraphRange("battery");
  const values = useMetricSeries("battery", range, history.map((h) => h.batteryPercent).filter((v): v is number => v !== null).slice(-60));
  return (
    <Sparkline
      values={values}
      width={28}
      height={14}
      // A window of at least 10 points around the recent range, so a slow drain still shows a slope.
      min={Math.max(0, Math.min(...values, percent) - 5)}
      max={Math.min(100, Math.max(Math.max(...values, percent) + 5, Math.min(...values, percent) + 10))}
      color={charging ? "var(--lb-green)" : percent <= 15 ? "var(--lb-red)" : "var(--lb-text)"}
    />
  );
}

export function StatusGroupWidget({ span }: WidgetProps) {
  const { t } = useI18n();
  const preview = usePreview();
  const settings = useSettings();
  const last = useTelemetryFields(TILE_FIELDS);
  const audio = useAudio();
  const ref = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [flyoutKept, setFlyoutKept] = useState(false);
  useEffect(() => {
    if (open) return setFlyoutKept(true);
    const timer = window.setTimeout(() => setFlyoutKept(false), FLYOUT_KEEP_MS);
    return () => window.clearTimeout(timer);
  }, [open]);
  const [page, setPage] = useState<"main" | "wifi" | "bluetooth" | "battery" | "network" | "power" | AvPage>("main");
  // Build 156: the volume and brightness tiles' « More » opens this panel on its Sound or Screens page.
  useEffect(() => {
    const onAsk = (e: Event) => {
      const want = (e as CustomEvent<AvPage>).detail;
      if (want !== "sound" && want !== "screens" && want !== "camera") return;
      setPage(want);
      setOpen(true);
    };
    window.addEventListener("lb-status-page", onAsk);
    return () => window.removeEventListener("lb-status-page", onAsk);
  }, []);
  // The sixth tile: Windows' power mode (Dell's thermal mode follows it when synced); its page has Dell's settings.
  const power = usePowerMode(open && !preview);
  // Optional: battery % and a small charge curve on the bar itself (off by default, as on Windows).
  const [showPercent, setShowPercent] = useLocalState<boolean>(BATTERY_PERCENT_KEY, legacyDetail());
  const [showCurve, setShowCurve] = useLocalState<boolean>(BATTERY_CURVE_KEY, legacyDetail());
  useEffect(() => {
    // Other monitors' bars follow a change made on this one.
    const onStorage = (e: StorageEvent) => {
      if (e.key === BATTERY_PERCENT_KEY) setShowPercent(e.newValue === "true");
      if (e.key === BATTERY_CURVE_KEY) setShowCurve(e.newValue === "true");
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [setShowPercent, setShowCurve]);
  const compact = useBarCompact();
  // Windows Update waits for a restart: the native tray's update icon (checked every 15 min, registry flags only).
  const [updatePending, setUpdatePending] = useState(false);
  useEffect(() => {
    if (preview) return;
    const check = () => void ipc.updatePending().then(setUpdatePending).catch(() => undefined);
    check();
    const id = window.setInterval(check, 15 * 60_000);
    return () => window.clearInterval(id);
  }, [preview]);
  const [awake, setAwake] = useState<KeepAwakeState | null>(null);
  const [brightness, setBrightness] = useState<BrightnessDisplay | null>(null);

  useEffect(() => {
    if (preview) return;
    void ipc.keepAwakeState().then(setAwake).catch(() => undefined);
    return subscribe("keepawake:update", setAwake);
  }, [preview]);
  useEffect(() => {
    if (!open || preview) return;
    // The laptop panel first: the slider a quick-settings user expects.
    void ipc
      .getBrightness()
      .then((list) => setBrightness(list.find((d) => d.internal) ?? list[0] ?? null))
      .catch(() => setBrightness(null));
  }, [open, preview]);

  const networkType = last?.networkType ?? "wifi";
  const adapter = last?.networkAdapter ?? null;
  const NetIcon = networkType === "ethernet" ? EthernetPort : networkType === "disconnected" ? WifiOff : Wifi;
  const netText = networkType === "ethernet" ? adapter ?? "Ethernet" : networkType === "disconnected" ? t("network.offline") : adapter ?? t("toggle.wifi");
  // Connected without internet (build 221): a dot on the Wi-Fi icon, and the way to the sign-in page one click away.
  const blocked = networkType === "wifi" ? last?.netBlocked ?? null : null;
  const blockedText = blocked === "signIn" ? "Wi-Fi needs a sign-in" : blocked ? "Wi-Fi has no internet" : null;
  const percent = last?.batteryPercent ?? null;
  const charging = last?.charging ?? false;
  // Plugged in, not charging (a charge limit holds it): its own mark, a plug, in the plain colour (build 214).
  const plugged = !charging && (last?.onAc ?? false);
  const BatIcon = batteryIconFor(percent, charging, plugged);
  const powerState = charging ? "charging" : plugged ? "plugged" : "battery";
  // Diagnostic (build 209): where the battery mark and its percentage really sit on this screen, once, to the log.
  // Richard still saw the number low on 208 although the preview measured it centred.
  const measured = useRef(false);
  useEffect(() => {
    if (preview || measured.current || percent === null) return;
    const timer = window.setTimeout(() => {
      const icon = ref.current?.querySelector<SVGSVGElement>("svg.lb-glyph-battery");
      const label = icon?.nextElementSibling as HTMLElement | null;
      const card = ref.current?.getBoundingClientRect();
      if (!icon || !label || !card) return;
      measured.current = true;
      const [i, l, cs] = [icon.getBoundingClientRect(), label.getBoundingClientRect(), getComputedStyle(label)];
      const probe = document.createElement("span");
      probe.style.cssText = "display:inline-block;width:0;height:0;vertical-align:baseline";
      label.appendChild(probe);
      const baseline = probe.getBoundingClientRect().bottom;
      probe.remove();
      const ctx = document.createElement("canvas").getContext("2d");
      let ink = NaN;
      if (ctx) {
        ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
        const m = ctx.measureText(label.textContent ?? "0");
        ink = baseline - (m.actualBoundingBoxAscent - m.actualBoundingBoxDescent) / 2;
      }
      const mid = card.top + card.height / 2;
      const n = (v: number) => v.toFixed(2);
      const body = icon.querySelector("rect")?.getBoundingClientRect();
      void ipc
        .layoutNote(
          `battery dpr=${window.devicePixelRatio} card h=${n(card.height)} icon box=${n(i.top + i.height / 2 - mid)} h=${n(i.height)} w=${n(i.width)} body=${body ? n(body.top + body.height / 2 - mid) : "-"} label box=${n(l.top + l.height / 2 - mid)} h=${n(l.height)} baseline=${n(baseline - mid)} ink=${n(ink - mid)} trim=${cs.getPropertyValue("text-box-trim")} edge=${cs.getPropertyValue("text-box-edge")} size=${cs.fontSize} lh=${cs.lineHeight} weight=${cs.fontWeight} display=${cs.display} charging=${charging} state=${powerState}`,
        )
        .catch(() => undefined);
    }, 8000);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preview, percent === null]);
  // Build 160: a keyboard or mouse at 20% or less puts a red dot on the battery icon.
  const [lowAccessories, setLowAccessories] = useState<[string, number][]>([]);
  useEffect(() => {
    if (preview) return;
    const load = () => void ipc.accessoriesLow().then(setLowAccessories).catch(() => undefined);
    load();
    const timer = window.setInterval(load, 120_000);
    return () => window.clearInterval(timer);
  }, [preview]);
  const level = volumeLevel(audio.volume, audio.muted);

  const openPage = (uri: string) => {
    setOpen(false);
    void ipc.openTarget(uri).catch(() => undefined);
  };
  const title = [blockedText ?? netText, audio.available ? (audio.muted ? t("volume.mute") : `${audio.volume}%`) : null, percent !== null ? `${percent}%${charging ? " ⚡" : plugged ? " · plugged in, not charging" : ""}` : null].filter(Boolean).join(" · ");

  return (
    <>
      <WidgetCard
        span={span}
        cardRef={ref}
        title={title}
        fit="value"
        className="cursor-pointer"
        onClick={() => {
          if (preview) return;
          setPage("main");
          setOpen((o) => !o);
        }}
        onWheel={(e) => {
          // Like the Windows volume icon: the wheel over the group changes the volume.
          if (preview || !audio.available) return;
          void ipc.audioStep(e.deltaY < 0 ? 2 : -2).then(setAudio).catch(() => undefined);
        }}
      >
        <div data-testid="status-group" className="flex h-full items-center gap-2 px-0.5">
          {updatePending && (
            <span
              role="button"
              title={t("sysmenu.updatePending")}
              aria-label={t("sysmenu.updatePending")}
              data-testid="status-update"
              className="flex items-center"
              style={{ color: "var(--lb-amber)" }}
              onClick={(e) => {
                e.stopPropagation();
                void ipc.openTarget("ms-settings:windowsupdate").catch(() => undefined);
              }}
            >
              <RefreshCw size={14} strokeWidth={2.2} />
            </span>
          )}
          <span className="relative flex items-center">
            <NetIcon size={15} strokeWidth={2.1} />
            {blocked && <span data-testid="net-blocked-dot" className="absolute -end-1 -top-0.5 h-[6px] w-[6px] rounded-full" style={{ background: "var(--lb-amber)" }} />}
          </span>
          {audio.available && <VolumeGlyph level={level} size={15} />}
          {percent !== null && showCurve && !compact && (
            <span className="lb-keep-size flex items-center" style={{ order: 1 }} data-testid="status-battery-detail">
              <BatteryCurve percent={percent} charging={charging} />
            </span>
          )}
          {percent !== null && (
            <span className="relative flex items-center gap-0.5" title={[plugged ? "Plugged in, not charging (a charge limit is holding the battery)" : null, ...lowAccessories.map(([n, b]) => `${n}: ${b}%`)].filter(Boolean).join("\n") || undefined}>
              {lowAccessories.length > 0 && <span data-testid="accessory-low-dot" className="absolute -end-0.5 -top-0.5 h-[6px] w-[6px] rounded-full" style={{ background: "var(--lb-red)" }} />}
              <BatIcon size={16} strokeWidth={2} className="lb-glyph-battery" style={{ color: charging ? "var(--lb-green)" : percent <= 15 ? "var(--lb-red)" : undefined }} />
              <span className={`${showPercent ? "" : "lb-caption "}font-semibold tabular-nums`} style={{ fontSize: "var(--lb-small, 11px)" }}>
                {percent}%
              </span>
            </span>
          )}
        </div>
      </WidgetCard>
      {(open || flyoutKept) && (
      <LiveFlyout anchor={ref} open={open} onClose={() => setOpen(false)}>
        {({ state, toggle, busy }, history) => {
        const radio = (key: "wifi" | "bluetooth") => ({ on: state(key), busy: busy === key, onToggle: () => void toggle(key) });
        return (
        <FlyoutPage id={page}>
        {page === "wifi" ? (
          <WifiView radioOn={state("wifi")} openPage={openPage} radio={radio("wifi")} onBack={() => setPage("main")} />
        ) : page === "network" ? (
          <NetworkPanel history={history} open={open && page === "network"} onBack={() => setPage("main")} />
        ) : page === "battery" ? (
          <BatteryPanel
            history={history}
            open={open && page === "battery"}
            onBack={() => setPage("main")}
            barOptions={[
              { label: "Show percentage on the bar", on: showPercent, toggle: () => setShowPercent((v) => !v) },
              { label: "Show charge curve on the bar", on: showCurve, toggle: () => setShowCurve((v) => !v) },
            ]}
          />
        ) : page === "power" ? (
          <PowerView open={open && page === "power"} onBack={() => setPage("main")} />
        ) : page === "sound" || page === "screens" || page === "camera" ? (
          <AvPanel page={page} openPage={openPage} onBack={() => setPage("main")} />
        ) : page === "bluetooth" ? (
          <BluetoothView radioOn={state("bluetooth")} openPage={openPage} radio={radio("bluetooth")} onBack={() => setPage("main")} />
        ) : (
          <div className="flex flex-col gap-3 p-1">
            {blocked && <SignInNotice blocked={blocked} openPage={openPage} />}
            <div className="grid grid-cols-3 gap-1.5">
              <Tile testId="cc-wifi" icon={NetIcon} label={t("toggle.wifi")} sub={blocked === "signIn" ? "Sign in" : blocked ? "No internet" : networkType === "wifi" ? adapter ?? undefined : undefined} on={state("wifi")} busy={busy === "wifi"} onToggle={() => void toggle("wifi")} onMore={() => setPage("wifi")} />
              <Tile testId="cc-bluetooth" icon={Bluetooth} label={t("toggle.bluetooth")} on={state("bluetooth")} busy={busy === "bluetooth"} onToggle={() => void toggle("bluetooth")} onMore={() => setPage("bluetooth")} />
              <Tile testId="cc-hotspot" icon={RadioTower} label={t("toggle.hotspot")} on={state("hotspot")} busy={busy === "hotspot"} onToggle={() => void toggle("hotspot")} />
              <Tile testId="cc-focus" icon={Moon} label={t("toggle.focus")} on={settings?.doNotDisturb ?? false} onToggle={() => !preview && void patchSettings((s) => ({ ...s, doNotDisturb: !s.doNotDisturb }))} />
              <Tile
                testId="cc-awake"
                icon={Coffee}
                label="Keep awake"
                on={awake ? awake.active : null}
                onToggle={() => !preview && void ipc.keepAwakeSet(awake?.active ? 0 : null, awake?.display ?? true).then(setAwake).catch(() => undefined)}
              />
              <Tile
                testId="cc-power"
                icon={PowerIcon}
                label="Power"
                sub={power.mode ? POWER_MODE_SHORT[currentMode(power.mode)] : undefined}
                on={power.mode ? currentMode(power.mode) === "performance" : null}
                // The tile opens the page; the mode is picked there (build 203; Richard, 2026-12-20: « i want to click on
                // the power thing instead of changing from efficiency to power to balanced it opens up the tab »).
                onToggle={() => setPage("power")}
                onMore={() => setPage("power")}
              />
            </div>
            <QuickHeadphones open={open} audio={audio} onAudio={setAudio} preview={preview} />
            {audio.available && (
              <div className="flex items-center gap-2">
                <button className="lb-icon-btn h-8 w-8 shrink-0" aria-label={audio.muted ? t("volume.unmute") : t("volume.mute")} onClick={() => void ipc.audioSetMute(!audio.muted).then(setAudio).catch(() => undefined)}>
                  <VolumeGlyph level={level} size={16} />
                </button>
                <VolumeSlider
                  testId="cc-volume"
                  feedback
                  value={audio.muted ? 0 : audio.volume}
                  onChange={(v) => void ipc.audioSetVolume(v).then(setAudio).catch(() => undefined)}
                  onStep={(d) => void ipc.audioStep(d).then(setAudio).catch(() => undefined)}
                  label={t("volume.title")}
                />
                <span className="w-9 shrink-0 text-end text-[11.5px] font-semibold tabular-nums">{audio.muted ? "0%" : `${audio.volume}%`}</span>
                <button data-testid="cc-audio-output" className="lb-icon-btn lb-focus h-8 w-6 shrink-0" title="Sound: devices, microphone, apps" aria-label="Sound" onClick={() => setPage("sound")}>
                  <ChevronRight size={14} className="rtl-flip" />
                </button>
              </div>
            )}
            {brightness && (
              <div className="flex items-center gap-2">
                <span className="flex h-8 w-8 shrink-0 items-center justify-center">
                  <SunMedium size={16} />
                </span>
                <VolumeSlider
                  testId="cc-brightness"
                  value={brightness.percent}
                  onChange={(v) => {
                    setBrightness({ ...brightness, percent: v });
                    void ipc.setBrightness(brightness.id, v).catch(() => undefined);
                  }}
                  onStep={(d) => {
                    const v = Math.min(100, Math.max(0, brightness.percent + d));
                    setBrightness({ ...brightness, percent: v });
                    void ipc.setBrightness(brightness.id, v).catch(() => undefined);
                  }}
                  label={brightness.name}
                />
                <span className="w-9 shrink-0 text-end text-[11.5px] font-semibold tabular-nums">{brightness.percent}%</span>
                <button data-testid="cc-screens" className="lb-icon-btn lb-focus h-8 w-6 shrink-0" title="Screens: brightness, resolution, arrangement" aria-label="Screens" onClick={() => setPage("screens")}>
                  <ChevronRight size={14} className="rtl-flip" />
                </button>
              </div>
            )}
            {/* No brightness to show (a desktop monitor without DDC): the Screens page is still one click away. */}
            {!brightness && (
              <button data-testid="cc-screens-row" className="lb-icon-btn lb-focus flex h-8 w-full items-center gap-2 px-2 text-[11.5px]" onClick={() => setPage("screens")}>
                <SunMedium size={14} />
                <span className="min-w-0 flex-1 truncate text-start">Screens</span>
                <ChevronRight size={12} className="shrink-0 opacity-70" />
              </button>
            )}
            <button
              data-testid="cc-network"
              className="lb-icon-btn lb-focus flex h-8 w-full items-center gap-2 px-2 text-[11.5px]"
              title="Network details"
              onClick={() => setPage("network")}
            >
              <NetIcon size={14} />
              <span className="min-w-0 flex-1 truncate text-start">{netText}</span>
              <span className="shrink-0 tabular-nums lb-muted">
                ↓ {formatBytesPerSecond(history[history.length - 1]?.netDownBps ?? 0)} · ↑ {formatBytesPerSecond(history[history.length - 1]?.netUpBps ?? 0)}
              </span>
              <ChevronRight size={12} className="shrink-0 opacity-70" />
            </button>
            <div className="flex items-center gap-1.5 border-t pt-2" style={{ borderColor: "var(--lb-track)" }}>
              {percent !== null && (
                <button
                  data-testid="cc-battery"
                  className="lb-icon-btn lb-focus flex h-7 items-center gap-1 px-2 text-[11.5px] font-semibold tabular-nums"
                  title="Battery details"
                  onClick={() => setPage("battery")}
                >
                  <BatIcon size={15} style={{ color: charging ? "var(--lb-green)" : undefined }} />
                  {percent}% · {batteryState(percent, charging || plugged, charging).toLowerCase()}
                  <ChevronRight size={12} className="opacity-70" />
                </button>
              )}
              {/* Build 159: the camera is one of the bottom row's shortcuts, not a line of its own. */}
              <button data-testid="cc-camera" className="lb-icon-btn lb-focus ms-auto h-7 w-7 shrink-0" title="Camera: picture, which camera, adjustments" aria-label="Camera" onClick={() => setPage("camera")}>
                <Camera size={14} />
              </button>
              <button className="lb-icon-btn lb-focus flex h-7 items-center gap-1 px-2 text-[11px]" title="Windows Quick Settings" onClick={() => openPage("native-wifi")}>
                <SlidersHorizontal size={13} />
                Windows
              </button>
              <button className="lb-icon-btn lb-focus h-7 w-7" title="Settings" aria-label="Windows Settings" onClick={() => openPage("ms-settings:")}>
                <Settings2 size={14} />
              </button>
            </div>
          </div>
        )}
        </FlyoutPage>
        );
        }}
      </LiveFlyout>
      )}
    </>
  );
}
