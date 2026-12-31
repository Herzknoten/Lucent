// Shared visual primitives for widgets.

import { Component, createContext, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, Clock, Settings2 } from "lucide-react";
import { restingRect } from "../lib/glide";
import { scheduleHitFlush, useHitRegion } from "../lib/hitRegions";
import { ipc } from "../lib/ipc";
import { FADE_MS, motion, prefersReducedMotion, useSmoothHeight } from "../lib/motion";
import { useI18n } from "../i18n";
import { GRAPH_RANGES, usePreview, type GraphRange } from "../lib/hooks";
import { useHub } from "../engine/DataHub";
import { clamp } from "../lib/format";
import { noteAction } from "../lib/reportErrors";
import type { ProviderId, Span } from "../types/lucent";

export function spanCss(span: Span): CSSProperties {
  const units = span === "1x1" ? 1 : span === "2x1" ? 2 : span === "3x1" ? 3 : 0;
  const height = "calc(var(--lb-height) - 2 * var(--lb-padding))";
  if (!units) return { height };
  return { width: `calc(var(--lb-unit) * ${units} + var(--lb-gap) * ${units - 1})`, height };
}

/**
 * Top-left of a `w`×`h` card opening beside `r` on the screen-centre side of a left / right dock,
 * vertically centred on it and clamped to the window (nothing clips off-screen).
 */
export function placeBeside(r: DOMRect, w: number, h: number, position: "left" | "right", gap = 10): { left: number; top: number } {
  const left = position === "left" ? r.right + gap : r.left - gap - w;
  return {
    left: clamp(left, 8, window.innerWidth - w - 8),
    top: clamp(r.top + r.height / 2 - h / 2, 8, window.innerHeight - h - 8),
  };
}

export function WidgetCard(props: {
  span: Span;
  children: ReactNode;
  onClick?: () => void;
  onWheel?: (e: React.WheelEvent) => void;
  className?: string;
  title?: string;
  cardRef?: RefObject<HTMLDivElement | null>;
  padded?: boolean;
  /** Highlight (AI quota warnings): amber ring for "warn", red for "critical". */
  alert?: "warn" | "critical" | null;
  /** 1x1 only: the capsule hugs its content (`icon` = 4px 7px, `value` = icon + value, 4px 8px) instead of a full unit. */
  fit?: "icon" | "value";
  /** Any span: as wide as its content (the full bar's readouts), keeping the span's height. */
  hug?: boolean;
  /** « as of 14:05 »: the data stopped updating. The content dims and a small clock marks it. */
  stale?: string | null;
}) {
  const { span, children, onClick, onWheel, className = "", cardRef, padded = true, alert, stale } = props;
  const title = stale ? `Not updating: this is ${stale === "old data" ? stale : `from ${stale.replace("as of ", "")}`}.${props.title ? `\n${props.title}` : ""}` : props.title;
  const fit = span === "1x1" ? props.fit : undefined;
  return (
    <div
      ref={cardRef}
      title={title}
      onClick={onClick}
      onWheel={onWheel}
      data-alert={alert ?? undefined}
      data-stale={stale ? "" : undefined}
      data-fit={fit}
      data-hug={props.hug ? "" : undefined}
      data-span={span}
      className={`lb-card relative flex shrink-0 items-center overflow-hidden ${props.hug ? "px-2" : padded && !fit ? "px-2.5" : ""} ${className}`}
      style={fit || props.hug ? { height: spanCss(span).height } : spanCss(span)}
    >
      {children}
      {stale && <Clock size={9} strokeWidth={2.8} className="lb-stale-mark" aria-label={stale} />}
    </div>
  );
}

type BoundaryProps = { span: Span; resetKey: unknown; children: ReactNode };

/** A widget that throws while rendering becomes a warning tile (right-click still removes it); React would unmount the whole dock. */
class Boundary extends Component<BoundaryProps, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  componentDidUpdate(prev: BoundaryProps) {
    if (this.state.error && prev.resetKey !== this.props.resetKey) this.setState({ error: null });
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <WidgetCard span={this.props.span} title={this.state.error.message} className="justify-center">
        <AlertTriangle size={15} strokeWidth={2.4} style={{ color: "var(--lb-amber)" }} />
      </WidgetCard>
    );
  }
}

/** The full-width bar's zone an item sits in (0 left, 2 middle, 4 right), or null on the floating dock. Widgets use it to
 *  drop their tile chrome and read as one row of icon + value + label, like the Windows 11 taskbar. */
const BarZone = createContext<number | null>(null);
export const BarZoneProvider = BarZone.Provider;
export function useBarZone(): number | null {
  return useContext(BarZone);
}

/** Full bar too crowded (Richard, 2026-12-09): the right zone gives up only its extras (the Claude session dots, the
 *  battery curve) before the left part of the bar starts to scroll. */
const BarCompact = createContext(false);
export const BarCompactProvider = BarCompact.Provider;
export function useBarCompact(): boolean {
  return useContext(BarCompact);
}

/** The inline style of an `.lb-range` slider: how far it is filled, and its colour. */
export function rangeStyle(value: number, min = 0, max = 100, color = "var(--lb-accent)"): CSSProperties {
  const v = max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;
  return { "--lb-v": v, "--lb-range": color } as CSSProperties;
}

/** The 1m / 1h / 1d / 1w / 1mo switch above a popup's graphs (iStat Menus style). */
export function RangePicker(props: { value: GraphRange; onChange: (r: GraphRange) => void; ranges?: GraphRange[]; labels?: Partial<Record<GraphRange, string>>; testId?: string }) {
  const ranges = GRAPH_RANGES.filter((r) => !props.ranges || props.ranges.includes(r.value));
  return (
    <div className="lb-range flex shrink-0 items-center gap-[2px] rounded-[6px] p-[2px]" style={{ background: "var(--lb-track)" }} role="radiogroup" data-testid={props.testId ?? "range-picker"}>
      {ranges.map((r) => {
        const on = r.value === props.value;
        return (
          <button
            key={r.value}
            role="radio"
            aria-checked={on}
            title={`Show the ${r.caption}`}
            className="lb-focus h-[18px] min-w-[26px] rounded-[4px] border-none px-1 text-[10.5px] font-semibold tabular-nums"
            style={{ background: on ? "var(--lb-card)" : "transparent", color: on ? "var(--lb-text)" : "var(--lb-text-muted, inherit)", opacity: on ? 1 : 0.7, boxShadow: on ? "0 1px 2px rgb(0 0 0 / 0.15)" : undefined }}
            onClick={(e) => {
              e.stopPropagation();
              props.onChange(r.value);
            }}
          >
            {props.labels?.[r.value] ?? r.label}
          </button>
        );
      })}
    </div>
  );
}

/** One full-bar readout: a 16 px glyph, the value (12 px semibold) and a small muted label under it. */
export function BarReadout(props: { icon: ReactNode; value: ReactNode; label?: ReactNode; testId?: string }) {
  return (
    <div className="lb-readout flex h-full min-w-0 items-center gap-2" data-testid={props.testId}>
      <span className="lb-keep-size flex h-5 w-5 shrink-0 items-center justify-center">{props.icon}</span>
      <div className="min-w-0 leading-[1.2]">
        <div className="truncate text-[12px] font-semibold tabular-nums">{props.value}</div>
        {props.label !== undefined && <div className="truncate text-[11px] lb-muted">{props.label}</div>}
      </div>
    </div>
  );
}

export function WidgetBoundary(props: { span: Span; children: ReactNode }) {
  // A settings change is what usually fixes a broken widget (a bad time zone): it retries then.
  const settings = useHub((s) => s.settings);
  return (
    <Boundary span={props.span} resetKey={settings}>
      {props.children}
    </Boundary>
  );
}

/**
 * A live value inside a capsule that hugs its content (`WidgetCard fit`): the slot keeps the width of `widest`, so
 * 9 % -> 12 % -> 100 % never resizes the capsule, the dock pill and its glass canvas (each resize re-captured the backdrop).
 */
export function StableValue(props: { widest: ReactNode; children: ReactNode; className?: string; style?: CSSProperties }) {
  return (
    <span className={`lb-stable inline-grid text-end ${props.className ?? ""}`} style={props.style}>
      <span aria-hidden className="invisible [grid-area:1/1]">{props.widest}</span>
      <span className="truncate [grid-area:1/1]">{props.children}</span>
    </span>
  );
}

export function ProgressBar(props: { value: number; color?: string; height?: number; className?: string }) {
  const { value, color = "var(--lb-accent)", height = 4, className = "" } = props;
  return (
    <div className={`w-full overflow-hidden rounded-full ${className}`} style={{ height, background: "var(--lb-track)" }}>
      <div
        className="h-full rounded-full"
        style={{ width: `${clamp(value, 0, 100)}%`, background: color, transition: "width 600ms cubic-bezier(0.2, 0.8, 0.2, 1)" }}
      />
    </div>
  );
}

export function usageColor(percent: number, base = "var(--lb-green)"): string {
  if (percent >= 90) return "var(--lb-red)";
  if (percent >= 70) return "var(--lb-amber)";
  return base;
}

export function Sparkline(props: { values: number[]; width: number; height: number; color?: string; fill?: boolean; max?: number; min?: number }) {
  const { values, width, height, color = "var(--lb-accent)", fill = true, max, min } = props;
  // A unique gradient id per curve: two curves of the same size and scale otherwise share the first one's colour.
  const uid = useId();
  if (values.length < 2) return <svg width={width} height={height} aria-hidden />;
  const hi = max ?? Math.max(...values, 1e-9);
  const lo = min ?? (max !== undefined ? 0 : Math.min(...values, 0));
  const span = hi - lo || 1;
  const step = width / (values.length - 1);
  const pts = values.map((v, i) => [i * step, height - 1 - ((v - lo) / span) * (height - 2)] as const);
  const line = pts.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
  const area = `${line} L${width},${height} L0,${height} Z`;
  const gid = `spark-${uid.replace(/[^a-zA-Z0-9_-]/g, "")}`;
  return (
    <svg width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden style={{ overflow: "visible" }}>
      {fill && (
        <defs>
          <linearGradient id={gid} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={color} stopOpacity={0.35} />
            <stop offset="100%" stopColor={color} stopOpacity={0} />
          </linearGradient>
        </defs>
      )}
      {fill && <path d={area} fill={`url(#${gid})`} />}
      <path d={line} fill="none" stroke={color} strokeWidth={1.5} strokeLinejoin="round" strokeLinecap="round" />
    </svg>
  );
}

/** A curve with its scale: the top, middle and bottom values down the left, hairlines across, and the time it
 *  covers underneath (Richard, 2026-12-18: « I don't even know what is 100% »). `what` says what the scale measures. */
export function AxisGraph(props: {
  values: number[];
  width: number;
  height: number;
  color?: string;
  max?: number;
  min?: number;
  /** Tick text; percent by default. */
  format?: (v: number) => string;
  /** Left end of the time axis, e.g. "24 h ago"; the right end is always now. */
  from?: string;
  /** What the scale measures, e.g. "% of battery charge". */
  what?: string;
}) {
  const { values, width, height, color, format = (v: number) => `${Math.round(v)}%`, from, what } = props;
  const hi = props.max ?? Math.max(...values, 1e-9);
  const lo = props.min ?? 0;
  const GUTTER = 30;
  const ticks = height >= 44 ? [hi, (hi + lo) / 2, lo] : [hi, lo];
  return (
    <div style={{ width }} data-testid="axis-graph">
      {what && <div className="mb-0.5 text-[9.5px] lb-faint" style={{ paddingInlineStart: GUTTER }}>{what}</div>}
      <div className="flex" dir="ltr">
        <div className="relative shrink-0 text-[9.5px] tabular-nums lb-faint" style={{ width: GUTTER, height }}>
          {ticks.map((v, i) => (
            <span
              key={i}
              className="absolute right-1.5 leading-none"
              style={{ top: `${(i / (ticks.length - 1)) * 100}%`, transform: i === 0 ? "translateY(-1px)" : i === ticks.length - 1 ? "translateY(calc(-100% + 1px))" : "translateY(-50%)" }}
            >
              {format(v)}
            </span>
          ))}
        </div>
        <div className="relative" style={{ width: width - GUTTER, height }}>
          {ticks.map((_, i) => (
            <span key={i} className="absolute inset-x-0" style={{ top: `${(i / (ticks.length - 1)) * 100}%`, height: 1, marginTop: i === ticks.length - 1 ? -1 : 0, background: "var(--lb-track)" }} />
          ))}
          <div className="absolute inset-0">
            <Sparkline values={values} width={width - GUTTER} height={height} color={color} max={hi} min={lo} />
          </div>
        </div>
      </div>
      {from && (
        <div className="mt-0.5 flex justify-between text-[9.5px] lb-faint" style={{ paddingInlineStart: GUTTER }} dir="ltr">
          <span>{from}</span>
          <span>now</span>
        </div>
      )}
    </div>
  );
}

/** "1 h ago" and the like for a graph range: the left end of its time axis. */
export function rangeStart(range: GraphRange): string {
  return { minute: "1 min ago", hour: "1 h ago", day: "24 h ago", week: "7 days ago", month: "30 days ago" }[range];
}

export function Ring(props: { value: number; size: number; stroke?: number; color?: string; children?: ReactNode }) {
  const { value, size, stroke = 4, color = "var(--lb-accent)", children } = props;
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const v = clamp(value, 0, 100) / 100;
  return (
    <div className="relative shrink-0" style={{ width: size, height: size }}>
      <svg width={size} height={size} className="-rotate-90">
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="var(--lb-track)" strokeWidth={stroke} />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke={color}
          strokeWidth={stroke}
          strokeLinecap="round"
          strokeDasharray={`${c * v} ${c}`}
          style={{ transition: "stroke-dasharray 700ms cubic-bezier(0.2, 0.8, 0.2, 1)" }}
        />
      </svg>
      {children && <div className="absolute inset-0 flex items-center justify-center">{children}</div>}
    </div>
  );
}

/** Open Settings on `tab`. The window is created on demand, so the tab travels in its URL; an
 *  already-open window is told to switch by the backend. */
export function openSettings(tab = "general"): void {
  void ipc.openWindow("settings", tab);
}

/** Unconfigured / error states shared by every provider widget. */
export function ProviderState(props: {
  span: Span;
  providerId: ProviderId;
  glyph: ReactNode;
  name: string;
  status: string;
  error: string | null;
  tab?: string;
}) {
  const { span, glyph, name, status, error, tab = "accounts" } = props;
  const preview = usePreview();
  const { t } = useI18n();
  const loading = status === "loading";
  return (
    <WidgetCard span={span} onClick={preview || loading ? undefined : () => openSettings(tab)} title={error ?? undefined}>
      <div className="flex min-w-0 items-center gap-2">
        <div className="shrink-0">{glyph}</div>
        <div className="min-w-0 leading-tight">
          <div className="truncate font-semibold">{name}</div>
          <div className="flex items-center gap-1 truncate lb-muted" style={{ fontSize: "var(--lb-small)" }}>
            {loading ? (
              <span style={{ animation: "lb-pulse 1.4s steps(10) infinite" }}>{t("common.loading")}</span>
            ) : status === "error" ? (
              <>
                <AlertTriangle size={10} className="shrink-0" style={{ color: "var(--lb-amber)" }} />
                <span className="truncate">{error ?? t("common.error")}</span>
              </>
            ) : (
              <>
                <Settings2 size={10} className="shrink-0" />
                <span className="truncate">{t("common.setup")}</span>
              </>
            )}
          </div>
        </div>
      </div>
    </WidgetCard>
  );
}

const CLOSE_MS = 130;

/** What a card looked like when its last flow ended or was cut short. */
type Look = { transform: string; opacity: string; shape?: Shape };

/**
 * The card grows out of its tile on the shared spring and shrinks back into it, faster and without a swing (transform
 * and opacity only, Web Animations API, no React render per frame). Closed while it still opens, or the other way
 * round, it turns back from where it is.
 */
function CardFlow(props: { anchor: RefObject<HTMLElement | null>; card: RefObject<HTMLDivElement | null>; look: RefObject<Look | null>; closing: boolean; onDone: () => void }) {
  const { anchor, card, look, closing } = props;
  const onDone = useRef(props.onDone);
  onDone.current = props.onDone;

  useLayoutEffect(() => {
    const cardEl = card.current;
    const a = anchor.current ? restingRect(anchor.current) : undefined;
    const p = cardEl?.getBoundingClientRect();
    if (!cardEl || !a || !p || p.width === 0) {
      onDone.current();
      return;
    }
    const above = p.top + p.height / 2 < a.top + a.height / 2;
    // From the middle of the tile, on the card's edge that faces it.
    const transformOrigin = `${Math.round(Math.min(p.width, Math.max(0, a.left + a.width / 2 - p.left)))}px ${above ? "100%" : "0%"}`;
    // Cut short while opening it goes back to where it came from: a full close starts large and only dips.
    const dip = closing && !look.current;
    const away: Look = { transform: `translateY(${(above ? 1 : -1) * (dip ? 8 : 14)}px) scale(${dip ? 0.96 : 0.9})`, opacity: "0" };
    const home: Look = { transform: "translateY(0px) scale(1)", opacity: "1" };
    const from = look.current ?? (closing ? home : away);
    const to = closing ? away : home;
    look.current = null;
    const { panel } = motion();
    const duration = closing ? CLOSE_MS : panel.ms;
    const fill = closing ? "forwards" : "backwards";
    const anims = [
      cardEl.animate([{ transform: from.transform, transformOrigin }, { transform: to.transform, transformOrigin }], { duration, easing: closing ? "cubic-bezier(0.4, 0, 1, 1)" : panel.easing, fill }),
      cardEl.animate([{ opacity: from.opacity }, { opacity: to.opacity }], { duration: closing ? CLOSE_MS : FADE_MS, fill }),
    ];
    let done = false;
    // A timer, not `finished`: a paused or replaced animation must never leave the card stuck.
    const timer = window.setTimeout(() => {
      done = true;
      onDone.current();
      // No transition event says so: the clickable area was measured while the card was smaller.
      scheduleHitFlush();
    }, duration + 20);
    return () => {
      window.clearTimeout(timer);
      if (!done && cardEl.isConnected) {
        const { transform, opacity } = getComputedStyle(cardEl);
        look.current = { transform, opacity };
      }
      anims.forEach((x) => x.cancel());
    };
  }, [anchor, card, look, closing]);
  return null;
}

/** The surface of the island `el` sits in. */
function isleRect(el: HTMLElement): DOMRect {
  const isle = el.closest<HTMLElement>("[data-island]")?.querySelector<HTMLElement>(":scope > .lb-isle-bg");
  return (isle ?? el).getBoundingClientRect();
}

const MORPH = ["left", "top", "width", "height", "borderRadius"] as const;
type Shape = Record<(typeof MORPH)[number], string>;

/**
 * The pill turns into the panel: its surface grows on the shared spring to the card's size while the contents come in,
 * and shrinks back without a swing. The surface is an empty box, so laying it out again each frame costs next to nothing.
 */
function MorphFlow(props: { anchor: RefObject<HTMLElement | null>; card: RefObject<HTMLDivElement | null>; look: RefObject<Look | null>; closing: boolean; onDone: () => void }) {
  const { anchor, card, look, closing } = props;
  const onDone = useRef(props.onDone);
  onDone.current = props.onDone;

  useLayoutEffect(() => {
    const cardEl = card.current;
    const bg = cardEl?.querySelector<HTMLElement>(":scope > .lb-morph-bg");
    const body = cardEl?.querySelector<HTMLElement>(":scope > .lb-morph-body");
    const a = anchor.current ? isleRect(anchor.current) : undefined;
    const p = cardEl?.getBoundingClientRect();
    if (!cardEl || !bg || !body || !a || !p || p.width === 0) {
      onDone.current();
      return;
    }
    const pill: Shape = { left: `${a.left - p.left}px`, top: `${a.top - p.top}px`, width: `${a.width}px`, height: `${a.height}px`, borderRadius: `${a.height / 2}px` };
    const full: Shape = { left: "0px", top: "0px", width: `${p.width}px`, height: `${p.height}px`, borderRadius: getComputedStyle(bg).borderRadius };
    // Cut short, it turns back from where it is.
    const stopped = look.current?.shape;
    const shown = look.current?.opacity ?? (closing ? "1" : "0");
    look.current = null;
    const { panel, follow } = motion();
    const { easing, ms } = closing ? follow : panel;
    const anims = [bg.animate([stopped ?? (closing ? full : pill), closing ? pill : full], { duration: ms, easing, fill: "both" })];
    if (closing) {
      anims.push(bg.animate([{ opacity: 1 }, { opacity: 1, offset: 0.6 }, { opacity: 0 }], { duration: ms, fill: "forwards" }));
      anims.push(body.animate([{ opacity: shown }, { opacity: 0 }], { duration: 80, fill: "forwards" }));
    } else {
      anims.push(body.animate([{ opacity: shown }, { opacity: 1 }], { duration: 160, delay: 60, fill: "backwards" }));
      anims.push(body.animate([{ translate: `0px ${a.top > p.top + p.height / 2 ? 14 : -14}px` }, { translate: "0px 0px" }], { duration: follow.ms, delay: 40, easing: follow.easing, fill: "backwards" }));
    }
    let done = false;
    const timer = window.setTimeout(() => {
      done = true;
      onDone.current();
      scheduleHitFlush();
    }, ms + 20);
    return () => {
      window.clearTimeout(timer);
      if (!done && cardEl.isConnected) {
        const at = getComputedStyle(bg);
        look.current = { transform: "", opacity: getComputedStyle(body).opacity, shape: Object.fromEntries(MORPH.map((k) => [k, at[k]])) as Shape };
      }
      anims.forEach((x) => x.cancel());
    };
  }, [anchor, card, look, closing]);
  return null;
}

/**
 * Popover rendered above (bottom dock) or below (top dock) its anchor, inside the dock window.
 * Grows out of its tile and shrinks back into it (`CardFlow`); reduced motion skips it.
 */
export function Popover(props: {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  width: number;
  children: ReactNode;
  /** Custom surface: no default menu background / padding (the caller styles it). */
  surface?: CSSProperties;
  testId?: string;
  /** The island the anchor sits in becomes the card and shrinks back into itself (top / bottom bar only). */
  morph?: boolean;
}) {
  const { anchor, open, onClose, width, children, surface, testId, morph } = props;
  const position = useHub((s) => s.position);
  const ref = useRef<HTMLDivElement | null>(null);
  const [style, setStyle] = useState<CSSProperties>({ visibility: "hidden" });
  // Stays mounted through the closing flow; `flow` (re)starts the card motion on each open / close.
  const [mounted, setMounted] = useState(open);
  const [flow, setFlow] = useState<"in" | "out" | null>(null);
  const wasOpen = useRef(open);
  const look = useRef<Look | null>(null);
  // `mounted`: the card is not in the DOM yet on the render where `open` flips, so register once it is.
  useHitRegion(ref, open && mounted, true);
  // From when it has finished opening; side docks centre the card on its tile, so theirs just changes.
  useSmoothHeight(ref, open && mounted && flow === null && (position === "bottom" || position === "top"));

  useLayoutEffect(() => {
    if (open === wasOpen.current) return;
    wasOpen.current = open;
    // Side docks only pop (CSS).
    const motion = !prefersReducedMotion() && (position === "bottom" || position === "top");
    if (open) {
      noteAction(`opened flyout ${anchor.current?.closest<HTMLElement>("[data-widget]")?.dataset.widget ?? testId ?? "popover"}`);
      setMounted(true);
      setFlow(motion ? "in" : null);
    } else if (motion) {
      setFlow("out");
    } else {
      setMounted(false);
    }
  }, [open]);

  useLayoutEffect(() => {
    const el = anchor.current;
    if (!open || !el) return;
    let placed = "";
    const place = () => {
      const r = morph ? isleRect(el) : restingRect(el);
      const left = clamp(r.left + r.width / 2 - width / 2, 8, window.innerWidth - width - 8);
      const side = position === "left" || position === "right" ? position : null;
      const next: CSSProperties = side
        ? { ...placeBeside(r, width, ref.current?.offsetHeight ?? 0, side), width }
        : morph
          ? position === "bottom"
            ? { left, bottom: window.innerHeight - r.bottom, width, maxHeight: r.bottom - 10 }
            : { left, top: r.top, width, maxHeight: window.innerHeight - r.top - 10 }
        : position === "bottom"
          // Cap to the room left on screen; the card scrolls instead of running off the top / bottom edge.
          ? { left, bottom: window.innerHeight - r.top + 10, width, maxHeight: r.top - 18, overflowY: "auto", overflowX: "hidden" }
          : { left, top: r.bottom + 10, width, maxHeight: window.innerHeight - r.bottom - 18, overflowY: "auto", overflowX: "hidden" };
      // Scrolling inside the card lands here too: re-render only when the card really has to move.
      const key = JSON.stringify(next);
      if (key === placed) return;
      placed = key;
      setStyle(next);
    };
    place();
    // The tile moves when the dock changes width while the card is open (an app opens, another
    // screen / DPI relayout): follow it. Event-driven, no per-frame measuring.
    const resized = new ResizeObserver(place);
    resized.observe(el.closest(".lb-pill") ?? document.documentElement, { box: "border-box" });
    // Beside a side dock the card is centred on its tile: re-centre when its content grows.
    if (ref.current) resized.observe(ref.current, { box: "border-box" });
    window.addEventListener("resize", place);
    // A full dock scrolls its strip under the wheel: scroll events do not bubble, so capture them.
    window.addEventListener("scroll", place, true);
    return () => {
      resized.disconnect();
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open, anchor, width, position, mounted, morph]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as Node;
      // A context menu opened from inside the popover (portaled to <body>) belongs to it.
      if (ref.current?.contains(target) || anchor.current?.contains(target) || (target as Element).closest?.('[role="menu"]')) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    const onBlur = () => onClose();
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey);
    window.addEventListener("blur", onBlur);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", onBlur);
    };
  }, [open, onClose, anchor]);

  const positioned = style.visibility !== "hidden";
  if (!mounted || (!open && !positioned)) return null;
  const closing = !open;
  const Flow = morph ? MorphFlow : CardFlow;
  return createPortal(
    <>
      <div
        ref={ref}
        // A closing card is already gone for queries and the pointer; only its picture remains.
        data-testid={closing ? undefined : testId}
        // Always set: dropping it after the flow would restart the CSS pop-in and flash the card.
        data-liquid=""
        className={morph ? "lb-pop lb-morph fixed z-50 flex flex-col" : surface ? "lb-pop fixed z-50" : "lb-menu lb-pop fixed z-50 p-3"}
        style={{
          ...surface,
          ...style,
          transformOrigin: { bottom: "bottom center", top: "top center", left: "center left", right: "center right" }[position],
          color: "var(--lb-text)",
          pointerEvents: closing ? "none" : undefined,
        }}
        onPointerDown={(e) => e.stopPropagation()}
        // Portaled, but React still bubbles to the dock: the wheel must scroll the popover, not the dock.
        onWheel={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.stopPropagation()}
      >
        {morph ? (
          <>
            <div aria-hidden className="lb-menu lb-morph-bg absolute inset-0" />
            <div className="lb-morph-body lb-thin-scroll relative min-h-0 overflow-y-auto overflow-x-hidden p-4">{children}</div>
          </>
        ) : (
          children
        )}
      </div>
      {positioned && flow && (
        <Flow
          key={flow}
          anchor={anchor}
          card={ref}
          look={look}
          closing={flow === "out"}
          onDone={() => (flow === "out" ? setMounted(false) : setFlow(null))}
        />
      )}
    </>,
    document.body,
  );
}

// ---------------------------------------------------------------- provider glyphs (original artwork)

function Tile(props: { bg: string; children: ReactNode; size?: number }) {
  const size = props.size ?? 22;
  return (
    <div className="flex shrink-0 items-center justify-center rounded-[7px]" style={{ width: size, height: size, background: props.bg }}>
      {props.children}
    </div>
  );
}

export function BrandGlyph(props: { id: string; size?: number }) {
  const s = props.size ?? 22;
  const inner = Math.round(s * 0.64);
  switch (props.id) {
    case "claude":
      return (
        // One SVG, badge and rays in the same coordinates: a separate inner SVG landed off centre at 125% scaling
        // (18 px tile, 12 px glyph: fractional margins). Richard, 2026-12-13: « claude icon is not centered ».
        <svg className="lb-brand shrink-0" width={s} height={s} viewBox="0 0 24 24" aria-hidden>
          <rect width="24" height="24" rx="7.6" fill="#D97757" />
          <g stroke="#fff" strokeWidth="1.5" strokeLinecap="round">
            {Array.from({ length: 8 }, (_, i) => {
              const a = (i * Math.PI) / 4;
              return <line key={i} x1={12 + Math.cos(a) * 2} y1={12 + Math.sin(a) * 2} x2={12 + Math.cos(a) * 6.6} y2={12 + Math.sin(a) * 6.6} />;
            })}
          </g>
        </svg>
      );
    case "gemini":
      return (
        <Tile bg="linear-gradient(135deg,#4F8DF7,#9B72F2 60%,#D96570)" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24">
            <path d="M12 1.5c.6 5.6 4.9 9.9 10.5 10.5-5.6.6-9.9 4.9-10.5 10.5C11.4 16.9 7.1 12.6 1.5 12 7.1 11.4 11.4 7.1 12 1.5z" fill="#fff" />
          </svg>
        </Tile>
      );
    case "chatgpt":
      return (
        <Tile bg="#10A37F" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2">
            <path d="M12 3l7.8 4.5v9L12 21l-7.8-4.5v-9z" />
            <circle cx="12" cy="12" r="2.6" />
          </svg>
        </Tile>
      );
    case "grok":
      return (
        <Tile bg="#111" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2.2" strokeLinecap="round">
            <circle cx="12" cy="12" r="8" />
            <line x1="6" y1="18" x2="18" y2="6" />
          </svg>
        </Tile>
      );
    case "deepseek":
      return (
        <Tile bg="#4D6BFE" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2.2" strokeLinecap="round">
            <path d="M3 14c3-5 6-5 9 0s6 5 9 0" />
            <circle cx="17" cy="8" r="1.2" fill="#fff" />
          </svg>
        </Tile>
      );
    case "glm":
      return (
        <Tile bg="#1F2A44" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#8AB4FF" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
            <path d="M6 6h12L6 18h12" />
          </svg>
        </Tile>
      );
    case "stripe":
      return <Letter bg="#635BFF" letter="S" size={s} />;
    case "polar":
      return (
        <Tile bg="#0B0B0F" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2">
            <circle cx="12" cy="12" r="8" />
            <ellipse cx="12" cy="12" rx="3.5" ry="8" />
          </svg>
        </Tile>
      );
    case "dodo":
      return <Letter bg="#F5B100" letter="D" size={s} color="#111" />;
    case "datafast":
      return (
        <Tile bg="#E5484D" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="#fff">
            <path d="M13 2L4 14h7l-1 8 9-12h-7z" />
          </svg>
        </Tile>
      );
    case "gmail":
      return (
        <Tile bg="#fff" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" strokeWidth="2.4" strokeLinejoin="round">
            <path d="M3 6.5V18h4V10l5 4 5-4v8h4V6.5l-9 6.5z" stroke="#EA4335" />
          </svg>
        </Tile>
      );
    case "x":
      return <Letter bg="#000" letter="𝕏" size={s} />;
    case "youtube":
      return (
        <Tile bg="#FF0033" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="#fff">
            <path d="M9 7.5v9l7.5-4.5z" />
          </svg>
        </Tile>
      );
    case "instagram":
      return (
        <Tile bg="linear-gradient(45deg,#FEDA75,#FA7E1E 30%,#D62976 60%,#962FBF 85%,#4F5BD5)" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2.2">
            <rect x="4" y="4" width="16" height="16" rx="5" />
            <circle cx="12" cy="12" r="3.6" />
            <circle cx="17" cy="7" r="0.8" fill="#fff" />
          </svg>
        </Tile>
      );
    case "tiktok":
      return (
        <Tile bg="#000" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="#fff">
            <path d="M16.6 3c.4 2.3 1.8 3.8 4.1 4v3.1a7.4 7.4 0 0 1-4-1.2v6.3a5.8 5.8 0 1 1-5.8-5.8c.3 0 .6 0 .9.1v3.2a2.7 2.7 0 1 0 1.8 2.5V3z" />
          </svg>
        </Tile>
      );
    case "github":
      return (
        <Tile bg="#24292F" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#fff" strokeWidth="2" strokeLinecap="round">
            <circle cx="12" cy="10" r="6" />
            <path d="M9 21v-3.5M15 21v-3.5M9 17.5c-3 .7-4-1-4.5-2" />
          </svg>
        </Tile>
      );
    case "leetcode":
      return (
        <Tile bg="#1A1A1A" size={s}>
          <svg width={inner} height={inner} viewBox="0 0 24 24" fill="none" stroke="#FFA116" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
            <path d="M14 4L7 11.5l7 7.5" />
            <path d="M10 12h9" stroke="#B3B3B3" />
          </svg>
        </Tile>
      );
    default:
      return <Letter bg="var(--lb-card-hover)" letter={props.id.slice(0, 1).toUpperCase()} size={s} />;
  }
}

function Letter(props: { bg: string; letter: string; size: number; color?: string }) {
  return (
    <Tile bg={props.bg} size={props.size}>
      <span style={{ color: props.color ?? "#fff", fontWeight: 800, fontSize: props.size * 0.56, lineHeight: 1 }}>{props.letter}</span>
    </Tile>
  );
}

// ---------------------------------------------------------------------------------------------
// Info panels: one shared look for every right-zone tile's popup (iStat Menus style). A header line,
// sections divided by hairlines, a history graph of one fixed height, label / value rows (label in the
// secondary colour, value right-aligned in tabular figures), then footer links.
// ---------------------------------------------------------------------------------------------

export const PANEL_WIDTH = 320;
export const PANEL_GRAPH_HEIGHT = 56;

export function PanelHeader(props: { title: ReactNode; value?: ReactNode; sub?: ReactNode; onBack?: () => void }) {
  return (
    <div className="px-1 pb-1.5">
      <div className="flex items-baseline justify-between gap-3">
        <span className="flex items-baseline gap-1 text-[13px] font-semibold">
          {props.onBack && (
            <button className="lb-icon-btn lb-focus -ms-1 h-6 w-6 self-center" aria-label="Back" onClick={props.onBack}>
              <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden>
                <path d="M10 3 5 8l5 5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
          )}
          {props.title}
        </span>
        {props.value !== undefined && <span className="text-[13px] font-semibold tabular-nums">{props.value}</span>}
      </div>
      {props.sub && <div className="mt-0.5 text-[11.5px] lb-muted">{props.sub}</div>}
    </div>
  );
}

export function PanelSection(props: { title?: ReactNode; children: ReactNode }) {
  return (
    <div className="border-t px-1 py-1.5" style={{ borderColor: "var(--lb-track)" }}>
      {props.title && <div className="mb-0.5 text-[10.5px] font-semibold uppercase tracking-wide lb-faint">{props.title}</div>}
      {props.children}
    </div>
  );
}

export function PanelRow(props: { label: ReactNode; value: ReactNode; title?: string }) {
  return (
    <div className="flex h-[20px] items-center justify-between gap-3 text-[12px]" title={props.title}>
      <span className="truncate lb-muted">{props.label}</span>
      <span className="shrink-0 text-end tabular-nums">{props.value}</span>
    </div>
  );
}

export function PanelGraph(props: { values: number[]; color?: string; max?: number; caption?: ReactNode; range?: GraphRange; what?: string }) {
  return (
    <div title={typeof props.caption === "string" ? props.caption : undefined}>
      <AxisGraph values={props.values} width={PANEL_WIDTH - 32} height={PANEL_GRAPH_HEIGHT} color={props.color} max={props.max} from={props.range && rangeStart(props.range)} what={props.what} />
    </div>
  );
}

export function PanelLinks(props: { links: { label: ReactNode; onClick: () => void }[] }) {
  return (
    <div className="flex flex-wrap gap-1.5 border-t px-1 pt-1.5" style={{ borderColor: "var(--lb-track)" }}>
      {props.links.map((l, i) => (
        <button key={i} className="lb-icon-btn lb-focus h-7 px-2.5 text-[11.5px]" onClick={l.onClick}>
          {l.label}
        </button>
      ))}
    </div>
  );
}

/** iStat-style mirrored traffic graph: one series rises above a centre line, the other hangs below it,
 *  both on one shared scale so their sizes compare. */
export function PanelMirrorGraph(props: { up: number[]; down: number[]; upColor?: string; downColor?: string; title?: string }) {
  const w = PANEL_WIDTH - 32;
  const h = PANEL_GRAPH_HEIGHT + 12;
  const mid = h / 2;
  const n = Math.max(props.up.length, props.down.length, 2);
  const peak = Math.max(1, ...props.up, ...props.down);
  const path = (values: number[], dir: 1 | -1) => {
    if (values.length < 2) return "";
    const step = w / (n - 1);
    const off = n - values.length;
    const pts = values.map((v, i) => `${((i + off) * step).toFixed(1)},${(mid - dir * (v / peak) * (mid - 1)).toFixed(1)}`);
    return `M${((off) * step).toFixed(1)},${mid} L${pts.join(" L")} L${w},${mid} Z`;
  };
  return (
    <svg width={w} height={h} viewBox={`0 0 ${w} ${h}`} role="img" aria-label={props.title} style={{ display: "block" }}>
      <title>{props.title}</title>
      <path d={path(props.down, 1)} fill={props.downColor ?? "var(--lb-accent)"} opacity={0.75} />
      <path d={path(props.up, -1)} fill={props.upColor ?? "var(--lb-muted)"} opacity={0.6} />
      <line x1={0} x2={w} y1={mid} y2={mid} stroke="var(--lb-track)" strokeWidth={1} />
    </svg>
  );
}
