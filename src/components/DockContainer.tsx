// The floating capsule: horizontal wheel scrolling with inertia, pointer drag-and-drop reordering
// with spring transitions (persisted to SQLite), vertical drag to snap between the top and bottom
// screen edges, fullscreen slide-away, liquid-glass backdrop, and the right-click menu.

import {
  AppWindow,
  Bell,
  Languages,
  Layers,
  LayoutGrid,
  Maximize2,
  Palette,
  PanelBottom,
  PanelLeft,
  PanelRight,
  PanelTop,
  Bug,
  Power,
  Ruler,
  Settings as SettingsIcon,
  Trash2,
  Zap,
  EyeOff,
  Clock,
  Gauge,
  Sparkles,
} from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { ContextMenu, type MenuItem } from "./ContextMenu";
import { DropVerbs } from "./DropVerbs";
import { MUSIC_HIDE, shownIn, spanIn, useBarContext, withAlways } from "../lib/barContext";
import { CODEX } from "../widgets/AiUsageWidgets";
import { barTiers, rowPairs } from "../lib/usageRows";
import { CPU_EXTRAS, cpuExtras } from "../widgets/SystemWidgets";
import { BACK, fitBar, sameFit, type FitTile, type Size } from "../lib/barFit";
import { BarEdge } from "./BarEdge";
import { TIMELINE_HIDE, TIMELINE_KINDS, toggleKind } from "../lib/timeline";
import { SENSITIVE_WIDGETS, usePresenting } from "../lib/presenting";
import { setMeeting, useMeeting } from "../lib/meeting";
import { setBarWidgets } from "../lib/barWidgets";
import { LiquidGlassCanvas } from "./LiquidGlassCanvas";
import { WindowsButton } from "./SystemMenu";
import { LiveIsland } from "./LiveIsland";
import { UpdateChip } from "./UpdateChip";
import { useUpdateState } from "../lib/updates";
import { BarCompactProvider, BarZoneProvider, openSettings, WidgetBoundary } from "./ui";
import { createPortal } from "react-dom";
import { getHub, useHub } from "../engine/DataHub";
import { APP_ICON_THEMES, GLASS_TINTS, SIZE_ORDER, SIZES, THEMES, THEME_ORDER, concentric, frostPreset, spanWidth } from "../engine/ThemeEngine";
import { LANGUAGES, useI18n } from "../i18n";
import { pushDragCapture, registerHitElement, scheduleHitFlush, useHitRegion } from "../lib/hitRegions";
import { isleBoxes, isleClip, PILL_ID, splitMiddle } from "../lib/isles";
import { usePillTimerEnd } from "../lib/pillTimer";
import { CentrePill } from "./CentrePill";
import { GLASS_BULGE, MAG_HEADROOM, attachMagnifier } from "../lib/magnify";
import { patchSettings, useSettings } from "../lib/hooks";
import { broadcast, ipc, isExtraDock, subscribe, type HitRect } from "../lib/ipc";
import { setMiniPlayerSpot } from "../widgets/MediaController";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { clamp } from "../lib/format";
import { emerge, glideFromPlaces, glideOffset, gliding, rememberPlaces } from "../lib/glide";
import { useAmbientColors } from "../lib/useAmbient";
import { getWidget, sanitizeLayout, widgetName } from "../widgets/WidgetRegistry";
import { SearchWidget } from "../widgets/SearchWidget";
import type { AiUsageData, LayoutItem, Span, UsageTier } from "../types/lucent";
import { isRtl } from "../lib/rtl";
import { BAR_STYLES, barStyle, barStyleName, withBarStyle } from "../lib/barStyle";

/** The full bar's timeline strip, logical px: `Settings::TIMELINE_STRIP` in settings.rs (the window and reserved band). */
const TIMELINE_STRIP = 8;

/** Islands: px between them, and how much lower than the pill they are at each long edge. */
const ISLE_GAP = 8;
/** px at the end of a scrolling strip that fade out. */
const EDGE_FADE = 24;
const ISLE_INSET: Record<string, number> = { xs: 1, compact: 1, medium: 3, large: 3 };

/** « Show desktop »: Windows' own toggle, like Win+D. */
function DesktopStrip() {
  const { t } = useI18n();
  return <button className="lb-desktop-strip lb-focus" onClick={() => void ipc.openWinxItem("desktop").catch(() => undefined)} aria-label={t("dock.showDesktop")} title={t("dock.showDesktop")} />;
}

/** Windows' notification panel, one click away: the taskbar that used to open it is hidden. */
function NotificationsButton() {
  return (
    <div data-zone={4} data-no-drag className="lb-bell flex shrink-0">
      <button type="button" data-fit="icon" className="lb-card lb-focus flex h-full flex-1 items-center justify-center" onClick={() => void ipc.toggleNotifications().catch(() => undefined)} title="Notifications (Win+N)" aria-label="Notifications">
        <Bell size={16} strokeWidth={2} />
      </button>
    </div>
  );
}

/** An island's own surface, and the strip between it and the screen edge that counts as part of it. */
function IsleSurface() {
  return (
    <>
      <span aria-hidden className="lb-isle-bg" />
      <span aria-hidden className="lb-isle-foot" />
    </>
  );
}

const SPRING = "transform 280ms cubic-bezier(0.2, 0.9, 0.3, 1.15)";

type Drag =
  | {
      kind: "reorder";
      id: string;
      /** The tiles on the bar, in layout order: `from`, `to` and `rects` count in these, not in the layout (which also
       *  holds tiles that are not shown now). */
      ids: string[];
      from: number;
      to: number;
      dx: number;
      rects: DOMRect[];
      settling: boolean;
    }
  | { kind: "snap"; dy: number; screenY: number }
  /** The music tile pulled up out of the bar: released far enough, it becomes the floating player. */
  | { kind: "tear"; id: string; dx: number; dy: number; x: number; y: number };

/** How far the music tile must be pulled out of the bar to detach. */
const TEAR_DISTANCE = 50;
/** A left / right dock is this much thicker than the size preset's horizontal bar. */
const SIDE_SCALE = 1.25;
/** Live glass still without a desktop frame after this long: no capture on this PC, show the readable smoke. */
const FIRST_FRAME_WAIT = 2500;
/** The pill's side that faces the screen centre, per docked edge. */
const INNER_SIDE = { bottom: "top", top: "bottom", left: "right", right: "left" } as const;

/** Preview of the floating player under the cursor while the music tile is pulled out (fixed: never clipped). */
function TearGhost(props: { x: number; y: number; out: boolean }) {
  const media = useHub((s) => s.media);
  return createPortal(
    <div
      aria-hidden
      className="pointer-events-none fixed z-[200] flex items-center gap-2.5 overflow-hidden rounded-[14px] ps-2.5 pe-3"
      style={{
        left: props.x - 165,
        top: props.y - 30,
        width: 330,
        height: 60,
        background: "rgb(22 22 26 / 0.94)",
        border: "1px solid rgb(255 255 255 / 0.1)",
        color: "#fff",
        opacity: props.out ? 0.95 : 0.6,
        transform: `scale(${props.out ? 1 : 0.9})`,
        transition: "opacity 140ms ease, transform 140ms ease",
        boxShadow: "0 10px 28px rgb(0 0 0 / 0.45)",
      }}
    >
      <div className="flex h-11 w-11 shrink-0 items-center justify-center overflow-hidden rounded-[8px]" style={{ background: "rgb(255 255 255 / 0.08)" }}>
        {media.thumbnail && <img src={media.thumbnail} alt="" className="h-full w-full object-cover" draggable={false} />}
      </div>
      <div className="min-w-0 flex-1 leading-tight">
        <div className="truncate text-[13px] font-semibold">{media.title}</div>
        <div className="truncate text-[11.5px]" style={{ color: "rgb(255 255 255 / 0.6)" }}>{media.artist}</div>
      </div>
    </div>,
    document.body,
  );
}

/** Same rule as the backend's snap_to_cursor: upper half of the monitor -> top edge. */
function edgeForScreenY(screenY: number): "top" | "bottom" {
  const scr = window.screen as Screen & { availTop?: number };
  const top = scr.availTop ?? 0;
  return screenY < top + scr.height / 2 ? "top" : "bottom";
}

interface Pending {
  x: number;
  y: number;
  pointerId: number;
  itemId: string | null;
  started: boolean;
  release: (() => void) | null;
}

function swallowNextClick(): void {
  const stop = (e: MouseEvent) => {
    e.stopPropagation();
    e.preventDefault();
  };
  window.addEventListener("click", stop, { capture: true, once: true });
  window.setTimeout(() => window.removeEventListener("click", stop, { capture: true }), 400);
}

const SEARCH_PALETTE: LayoutItem = { instanceId: "search-palette", widgetId: "search", span: "1x1" };

/** Full-width bar, Windows-style: apps on the left, widgets in the middle, the tray side (status, toggles, clock)
 * on the right. Zones are CSS `order` inside the one strip, so drag-reorder and the magnifier work as before. */
const LEFT_ZONE = new Set(["apps", "search", "desktops"]);
const RIGHT_ZONE = new Set(["claude-sessions", "syncfit", "health", "hidden-tray", "keep-awake", "status", "quick-toggles", "network", "battery", "volume", "brightness", "mic", "keyboard", "usb", "alerts", "clock"]);
/** App icon size on the full-width bar, by bar height, from Windows itself: the 40 px Windows 10 taskbar and the 48 px
 *  Windows 11 taskbar both draw 24 px app icons; the 30 px « small buttons » taskbar drew 16 px. Half the bar height
 *  (the old rule) gave 20 px at 40 px, a step smaller than Windows (Richard, 2026-12-09). */
const FULL_BAR_ICON: Record<string, number> = { xs: 20, compact: 24, medium: 24, large: 28 };

function zoneOrder(widgetId: string): number {
  return LEFT_ZONE.has(widgetId) ? 0 : RIGHT_ZONE.has(widgetId) ? 4 : 2;
}
/** Stable: the user's order is kept inside each zone. */
function zoneSorted(items: LayoutItem[]): LayoutItem[] {
  return items
    .map((item, i) => ({ item, i, z: zoneOrder(item.widgetId) }))
    .sort((a, b) => a.z - b.z || a.i - b.i)
    .map((x) => x.item);
}

export function DockContainer() {
  const settings = useSettings();
  const barContext = useBarContext(settings?.barContext);
  const i18n = useI18n();
  const { t } = i18n;
  const position = useHub((s) => s.position);
  // Left / right: a column as thin as the bar is tall, square tiles, like a taskbar docked to a side.
  const vertical = position === "left" || position === "right";
  const fullscreen = useHub((s) => s.fullscreen);
  // « Distance du bord »: the backend sized the window with this margin (`dock:layout`), the setting until it says.
  // « Pleine largeur »: a top / bottom bar across the whole edge, flush with it, square corners (like the taskbar).
  // « Islands » (build 243): the full bar's zones and widths, drawn as capsules around a centre pill.
  const islands = !vertical && (settings?.barIslands ?? false);
  const bell = settings?.barNotifications !== false;
  const full = !vertical && ((settings?.fullWidth ?? false) || islands);
  usePillTimerEnd(!isExtraDock);
  const presenting = usePresenting();
  const meeting = useMeeting();
  const edgeGap = useHub((s) => s.dockLayout?.edgeMargin) ?? (full && !islands ? 0 : settings?.dockOffset ?? 10);
  const [rawLayout, setLayout] = useState<LayoutItem[] | null>(null);
  // Full-width bar: the strip shows zone order (left, middle, right), so drag-reorder, the context menu and persist
  // all work on that same order; a reorder then saves the layout zone-sorted.
  const layout = useMemo(() => (full && rawLayout ? zoneSorted(rawLayout) : rawLayout), [rawLayout, full]);
  useEffect(() => {
    if (full && rawLayout) setBarWidgets(rawLayout.map((i) => i.widgetId));
  }, [full, rawLayout]);
  /** Middle-zone tiles that can shrink to 1x1 when the full bar overflows, rightmost first. */
  const windowLayout = (what: "save" | "restore") => {
    const toast = (title: string, subtitle: string) => void ipc.pushToast({ id: `windows-${Date.now()}`, kind: "system", title, subtitle }).catch(() => undefined);
    if (what === "save") {
      void ipc
        .windowLayoutSave(barContext)
        .then((n) => toast("Window arrangement remembered", `${n} window${n === 1 ? "" : "s"}, for when you are ${barContext === "desk" ? "at the desk" : "away"}`))
        .catch((e) => toast("Could not remember the windows", String(e)));
    } else {
      void ipc
        .windowLayoutRestore(barContext)
        .then(([moved, open]) => toast("Windows put back", `${moved} of ${open} open windows moved`))
        .catch((e) => toast("Windows not moved", String(e)));
    }
  };
  // Build 152: screen brightness and contrast, remembered per desk / away and put back on docking or undocking.
  const screenProfile = (what: "save" | "restore") => {
    const toast = (title: string, subtitle: string) => void ipc.pushToast({ id: `screens-${Date.now()}`, kind: "system", title, subtitle }).catch(() => undefined);
    const where = barContext === "desk" ? "at the desk" : "away";
    if (what === "save") {
      void ipc
        .monitorProfileSave(barContext)
        .then((n) => toast("Screen settings remembered", `Brightness and contrast of ${n} screen${n === 1 ? "" : "s"}, for when you are ${where}`))
        .catch((e) => toast("Could not remember the screens", String(e)));
    } else {
      void ipc
        .monitorProfileApply(barContext)
        .then(([set, saved]) => toast("Screen settings put back", `${set} of ${saved} remembered screens set`))
        .catch((e) => toast("Screens not changed", String(e)));
    }
  };
  const lastContext = useRef<string | null>(null);
  useEffect(() => {
    const before = lastContext.current;
    lastContext.current = barContext;
    if (before === null || before === barContext) return;
    // Monitors take a few seconds to answer after docking.
    const timer = window.setTimeout(() => void ipc.monitorProfileApply(barContext, true).catch(() => undefined), 5000);
    return () => window.clearTimeout(timer);
  }, [barContext]);
  // Full bar: the tiles whose size `fitBar` decides, in bar order. The left zone (apps, search) keeps its sizes.
  // Nothing has played for a while (and no music app is open): the music tile steps aside, and what is beside it glides over.
  const restingNow = useHub((s) => !!s.media.resting) && settings?.musicHideMinutes !== 0;
  const [musicRests, setMusicRests] = useState(restingNow);
  useEffect(() => {
    if (restingNow === musicRests) return;
    rememberPlaces();
    setMusicRests(restingNow);
  }, [restingNow, musicRests]);
  const fitTiles = useMemo<FitTile[]>(
    () => [
      // First of the middle: the last to give room.
      ...(islands ? [{ id: PILL_ID, zone: 2, want: "2x1", fixed: false, sizes: ["1x1", "2x1"] } satisfies FitTile] : []),
      ...(full
        ? (layout ?? []).flatMap((it): FitTile[] => {
            const def = getWidget(it.widgetId);
            const want = spanIn(it, barContext);
            const zone = zoneOrder(it.widgetId);
            if (!def || want === "auto" || zone === 0 || def.sizes.length < 2) return [];
            const top = def.growTo ?? def.sizes[def.sizes.length - 1];
            return [{ id: it.instanceId, zone, want, fixed: !!it.always, sizes: def.sizes, growTo: top === "auto" ? undefined : top }];
          })
        : []),
    ],
    [layout, full, islands, barContext],
  );
  const [drag, setDrag] = useState<Drag | null>(null);
  const [instant, setInstant] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; instanceId: string | null } | null>(null);
  const [glassActive, setGlassActive] = useState(false);

  const pillRef = useRef<HTMLDivElement | null>(null);

  // Alt+Space on a dock with no Search widget shown: the search opens as a palette over the bar.
  const [searchPalette, setSearchPalette] = useState(false);
  const hasSearch = useRef(false);
  hasSearch.current = !!layout?.some((i) => i.widgetId === "search") && !settings?.disabledModules?.includes("search");
  useEffect(
    () =>
      subscribe("search:summon", (label) => {
        if (label === getCurrentWindow().label && !hasSearch.current) setSearchPalette(true);
      }),
    [],
  );

  // The floating music player was dropped: any overlap with the bar (generous margin) takes it back, and so
  // does a drop anywhere along the docked screen edge (the bar may be slid away by auto-hide).
  useEffect(
    () =>
      subscribe("miniplayer:dropped", (drop) => {
        const pill = pillRef.current?.getBoundingClientRect();
        if (!pill) return;
        void getCurrentWindow()
          .innerPosition()
          .then((origin) => {
            const dpr = window.devicePixelRatio || 1;
            const m = { left: (drop.x - origin.x) / dpr, top: (drop.y - origin.y) / dpr, right: (drop.x + drop.width - origin.x) / dpr, bottom: (drop.y + drop.height - origin.y) / dpr };
            const slack = 80;
            const overlaps = (r: { left: number; top: number; right: number; bottom: number }) => m.left < r.right && m.right > r.left && m.top < r.bottom && m.bottom > r.top;
            const nearBar = overlaps({ left: pill.left - slack, top: pill.top - slack, right: pill.right + slack, bottom: pill.bottom + slack });
            // Dropped anywhere close to the docked screen edge (bar visible or slid away): back in the dock.
            const band = 220;
            const edge = positionRef.current;
            const atEdge =
              edge === "bottom" ? m.bottom > window.innerHeight - band
              : edge === "top" ? m.top < band
              : edge === "left" ? m.left < band
              : m.right > window.innerWidth - band;
            if (nearBar || atEdge) void broadcast("miniplayer:attach", null);
          })
          .catch(() => undefined);
      }),
    [],
  );
  const scrollRef = useRef<HTMLDivElement | null>(null);
  // Magnification: label pill + a hit region that also covers the headroom while icons are grown.
  const magLabelRef = useRef<HTMLDivElement | null>(null);
  const headroomRef = useRef<HTMLDivElement | null>(null);
  const magnifying = useRef(false);
  const headroomOff = useRef<(() => void) | null>(null);
  // Refs, not state: the hover animation starting and settling must not render the whole bar.
  // Islands: as wide as the screen, it would take the clicks between them, and their icons never grow past the capsule.
  const isleStyle = useRef(islands);
  isleStyle.current = islands;
  const syncHeadroom = () => {
    const el = headroomRef.current;
    if (el && magnifying.current && !isleStyle.current && !getHub().fullscreen) headroomOff.current ??= registerHitElement(el);
    else {
      headroomOff.current?.();
      headroomOff.current = null;
    }
  };
  useEffect(syncHeadroom, [fullscreen, islands]);
  useEffect(
    () => () => {
      headroomOff.current?.();
      headroomOff.current = null;
    },
    [],
  );
  const itemRefs = useRef(new Map<string, HTMLDivElement>());
  // Full bar: the middle zone is centred on the screen, like the Windows 11 taskbar, not between the left and right
  // zones (it moved whenever an app or tray icon came or went). The shorter side's spacer takes the difference.
  const [centerShift, setCenterShift] = useState(0);
  /** Islands: how many middle widgets stand before the pill. */
  const [split, setSplit] = useState<number | null>(null);
  const rightRef = useRef<HTMLDivElement | null>(null);
  /** Islands: the blur behind them follows the capsules. */
  const moveSurfaces = useRef<() => void>(() => undefined);
  // Every tile's size on this screen (`fitBar`). With room to spare the automatic tiles grow. Too crowded (Richard,
  // 2026-12-09: « too much in the center, the right side is bleeding ») they give that back, then (« bottom right can be
  // compromised to no claude light and battery no curve, but that's it ») the right zone drops those two (`compact`),
  // then the middle's automatic tiles go below their size, rightmost first, then the left part (apps, middle) scrolls.
  // The right zone sits outside the scroller and never clips. The two extras come back once every tile has its chosen
  // size again and their own measured width fits beside that: guessed, the bar would hide and show them in turns.
  const [fit, setFit] = useState<ReadonlyMap<string, Size>>(() => new Map());
  const [compact, setCompact] = useState(false);
  /** The strip and the window as the extras went, until the next measure says what they took. */
  const compactAt = useRef<{ strip: number; window: number } | null>(null);
  const extras = useRef(0);
  const spareBefore = useRef<HTMLDivElement | null>(null);
  const spareAfter = useRef<HTMLDivElement | null>(null);
  /** px each tile took the last time it was shown at a size. */
  const widths = useRef(new Map<string, number>());
  useEffect(() => widths.current.clear(), [settings?.size, settings?.quietBar, settings?.language]);
  // One observer for the bar's lifetime, and a measurement only when something it reads changed: every render (each media
  // event, each drag move) used to build a new observer and measure all tiles twice.
  const measureRef = useRef<() => void>(() => undefined);
  measureRef.current = () => {
    const strip = scrollRef.current;
    const pill = pillRef.current;
    // Slid away or sliding, the pill is scaled about its middle: measured as it rests (nothing measures again after).
    const scale = pill ? new DOMMatrixReadOnly(getComputedStyle(pill).transform).a || 1 : 1;
    const mid = window.innerWidth / 2;
    const atRest = (x: number) => mid + (x - mid) / scale;
    let leftEdge = 0;
    let rightEdge = window.innerWidth;
    for (const el of itemRefs.current.values()) {
      const zone = el.dataset.zone;
      const box = el.getBoundingClientRect();
      if (box.width === 0) continue;
      if (zone === "0") leftEdge = Math.max(leftEdge, atRest(box.right));
      else if (zone === "4") rightEdge = Math.min(rightEdge, atRest(box.left));
    }
    // No tile on that side: the bell, or a badge, alone.
    if (rightEdge === window.innerWidth && rightRef.current) rightEdge = Math.min(rightEdge, atRest(rightRef.current.getBoundingClientRect().left));
    // Islands: the whole row is packed, and the pill is what stands in the middle of the screen.
    const pillBox = islands ? itemRefs.current.get(PILL_ID)?.getBoundingClientRect() : undefined;
    let lean = window.innerWidth - rightEdge - leftEdge;
    if (pillBox && spareBefore.current && spareAfter.current) {
      const at = atRest(pillBox.left + pillBox.width / 2);
      const room = spareBefore.current.offsetWidth + spareAfter.current.offsetWidth;
      // From the pill to where the spare room begins on each side, whichever way the bar reads.
      const [first, last] = [spareBefore.current.getBoundingClientRect(), spareAfter.current.getBoundingClientRect()];
      const before = Math.abs(at - atRest(isRtl() ? first.left : first.right));
      const after = Math.abs(atRest(isRtl() ? last.right : last.left) - at);
      lean = clamp(after - before, -room, room);
    }
    /** Fixed frame around what the two extras give and take. */
    const roomFor = (s: HTMLElement) => (islands ? (pill?.clientWidth ?? 0) - (rightRef.current?.offsetWidth ?? 0) : s.clientWidth);
    const shift = Math.round(lean);
    // Re-centring puts the middle back where it was before the layout moved it aside: nothing to glide, unless a
    // glide that began in this same frame still shows the old places.
    const recentred = Math.abs(centerShift - shift) > 1;
    // Not under a drag: its rects were taken when it began.
    if (strip && !drag) {
      // Layout px: the slide's scale does not count.
      const free = (spareBefore.current?.offsetWidth ?? 0) + (spareAfter.current?.offsetWidth ?? 0) - Math.max(0, strip.scrollWidth - strip.clientWidth);
      const now = new Map<string, Size>();
      const shown = fitTiles.filter((t) => {
        const el = itemRefs.current.get(t.id);
        // Switched off, or a tile with nothing to show: no room to give or take.
        if (!el || el.offsetWidth === 0) return false;
        const at = el.dataset.size as Size;
        now.set(t.id, at);
        widths.current.set(`${t.id} ${at}`, el.offsetWidth);
        return true;
      });
      const widthOf = (id: string, s: Size) => widths.current.get(`${id} ${s}`) ?? spanWidth(s, SIZES[settings?.size ?? "medium"]);
      if (compact) {
        const at = compactAt.current;
        if (at) extras.current = at.window === window.innerWidth ? Math.max(0, roomFor(strip) - at.strip) : 0;
        compactAt.current = null;
        const own = shown.reduce((n, t) => n + widthOf(t.id, now.get(t.id)!) - widthOf(t.id, t.want), free);
        if (own >= extras.current + BACK) {
          rememberPlaces();
          setCompact(false);
          return;
        }
      }
      let next = fitBar(shown, { free, now }, widthOf, now, settings?.growWidgets !== false);
      if (!compact && shown.some((t) => next.get(t.id)! < t.want)) {
        // The right zone's two extras go first; what is still missing after that shows in the next measure.
        compactAt.current = { strip: roomFor(strip), window: window.innerWidth };
        setCompact(true);
        next = new Map(shown.map((t) => [t.id, t.want]));
      } else if (!compact && free < 0 && shown.every((t) => now.get(t.id)! <= t.want)) {
        compactAt.current = { strip: roomFor(strip), window: window.innerWidth };
        setCompact(true);
      }
      if (islands && sameFit(fit, next)) {
        const wide = (zone: string) => [...itemRefs.current.values()].reduce((n, el) => (el.dataset.zone === zone && el.dataset.instance !== PILL_ID && el.offsetWidth > 0 ? n + el.offsetWidth + ISLE_GAP : n), 0);
        const middle = (layout ?? []).flatMap((it) => {
          const el = itemRefs.current.get(it.instanceId);
          return el?.dataset.zone === "2" ? [el.offsetWidth > 0 ? el.offsetWidth + ISLE_GAP : 0] : [];
        });
        const start = pill?.querySelector<HTMLElement>('[data-island="start"]')?.offsetWidth ?? 0;
        // What of the strip can be seen: its padding is room for gliding, not for tiles.
        const visible = strip.scrollWidth - strip.clientWidth > 1 ? strip.clientWidth : Infinity;
        const at = splitMiddle(start + ISLE_GAP + wide("0"), (rightRef.current?.offsetWidth ?? 0) + ISLE_GAP, middle, split, visible - wide("0") - (itemRefs.current.get(PILL_ID)?.offsetWidth ?? 0) - EDGE_FADE);
        if (at !== split) {
          rememberPlaces();
          setSplit(at);
        }
      }
      if (!sameFit(fit, next) && (!recentred || gliding())) rememberPlaces();
      setFit((prev) => (sameFit(prev, next) ? prev : next));
    }
    if (recentred && gliding()) rememberPlaces();
    // An island moves without changing size, which nothing else reports.
    if (islands) {
      if (recentred) rememberPlaces();
      scheduleHitFlush();
      moveSurfaces.current();
    }
    setCenterShift((prev) => (Math.abs(prev - shift) > 1 ? shift : prev));
  };
  // Tiles that change size or place glide there.
  useLayoutEffect(() => {
    glideFromPlaces();
    moveSurfaces.current();
    if (islands) scheduleHitFlush();
  }, [fit, compact, centerShift, split]);
  // The bar comes back over the edge: its tiles follow in a wave from the pointer.
  const wasAway = useRef(fullscreen);
  useEffect(() => {
    const back = wasAway.current && !fullscreen;
    wasAway.current = fullscreen;
    if (back) void emerge(position);
  }, [fullscreen, position]);
  const watched = useRef<{ ro: ResizeObserver; tiles: Set<Element> } | null>(null);
  useEffect(() => {
    if (!full) return;
    const measure = () => measureRef.current();
    const ro = new ResizeObserver(measure);
    // The strip too: a badge or the update chip beside it moves the tiles without resizing any.
    if (scrollRef.current) ro.observe(scrollRef.current);
    watched.current = { ro, tiles: new Set() };
    window.addEventListener("resize", measure);
    return () => {
      ro.disconnect();
      watched.current = null;
      window.removeEventListener("resize", measure);
    };
  }, [full]);
  // Tiles come and go with the layout, the context and switched-off modules: the observer follows them.
  useEffect(() => {
    const w = watched.current;
    if (!w) return;
    const tiles = new Set<Element>(itemRefs.current.values());
    // Islands: the strip is only as wide as its tiles, so what stands beside it says itself when it changes.
    if (islands) for (const el of [rightRef.current, pillRef.current?.querySelector('[data-island="start"]')]) if (el) tiles.add(el);
    if (tiles.size === w.tiles.size && [...tiles].every((el) => w.tiles.has(el))) return;
    for (const el of w.tiles) if (!tiles.has(el)) w.ro.unobserve(el);
    for (const el of tiles) if (!w.tiles.has(el)) w.ro.observe(el);
    w.tiles = tiles;
    measureRef.current();
  });
  // Each step measures again until nothing changes; a drag's end puts the moved tiles back in place.
  const dragging = drag !== null;
  useEffect(() => {
    if (full) measureRef.current();
  }, [full, islands, fitTiles, fit, compact, split, dragging, settings?.growWidgets]);
  const pending = useRef<Pending | null>(null);
  const finishRef = useRef<(e?: { pointerId: number; screenX: number; screenY: number }) => void>(() => undefined);
  const scrollTarget = useRef<number | null>(null);
  const scrollAnim = useRef(0);

  useHitRegion(pillRef, !fullscreen && !islands);
  // Islands: each capsule by itself, and the strip of screen under it. What lies between them belongs to the windows below.
  const isleHits = useRef(new Map<HTMLElement, () => void>());
  useEffect(() => {
    const now = new Set(islands && !fullscreen ? pillRef.current?.querySelectorAll<HTMLElement>("[data-island], .lb-isle-foot, .lb-desktop-strip") : []);
    for (const [el, off] of isleHits.current) {
      if (now.has(el)) continue;
      off();
      isleHits.current.delete(el);
    }
    for (const el of now) if (!isleHits.current.has(el)) isleHits.current.set(el, registerHitElement(el));
  });
  useEffect(
    () => () => {
      for (const off of isleHits.current.values()) off();
      isleHits.current.clear();
    },
    [],
  );
  // The strip under an island is the island: a press there goes to what is straight above (below, on a top bar).
  useEffect(() => {
    if (!islands) return;
    const pass = (e: MouseEvent) => {
      const foot = (e.target as Element | null)?.closest?.(".lb-isle-foot");
      const isle = foot?.parentElement?.getBoundingClientRect();
      if (!isle) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      const y = isle.top + isle.height / 2;
      const hit = document.elementsFromPoint(e.clientX, y).find((el) => foot!.parentElement!.contains(el) && !el.matches(".lb-isle-bg, .lb-isle-foot"));
      // Pointer events keep their true place: a drag is told from a click by how far the next, real move is from here.
      const pointer = e instanceof PointerEvent && e.type.startsWith("pointer");
      const copy = { bubbles: true, cancelable: true, composed: true, clientX: e.clientX, clientY: pointer ? e.clientY : y, screenX: e.screenX, screenY: e.screenY, button: e.button, buttons: e.buttons, ctrlKey: e.ctrlKey, shiftKey: e.shiftKey, altKey: e.altKey };
      hit?.dispatchEvent(pointer ? new PointerEvent(e.type, { ...copy, pointerId: e.pointerId, pointerType: e.pointerType, isPrimary: e.isPrimary }) : new MouseEvent(e.type, copy));
    };
    const kinds = ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "auxclick", "contextmenu"] as const;
    for (const k of kinds) window.addEventListener(k, pass, true);
    return () => {
      for (const k of kinds) window.removeEventListener(k, pass, true);
    };
  }, [islands]);

  const theme = THEMES[settings?.theme ?? "liquid-glass"] ?? THEMES["liquid-glass"];
  const size = SIZES[settings?.size ?? "medium"];
  // Mode Clear: no bar surface (and no glass capture), every widget floats in its own capsule.
  const clear = !islands && (settings?.clearMode ?? false);
  // « Effet de bulle »: solid themes also run the shader (over a flat colour) so their capsule can swell.
  const bulgeOn = settings?.glassBulge ?? true;
  // Fully transparent: no shader at all (it would paint a capsule), so no capture and no bulge either.
  // Islands have no single capsule to swell: the shader only blurs, cut to their shapes, and solid themes need none.
  // Mode Clear stops the desktop capture (`uses_glass_capture`), in every style.
  const glassWanted = !(settings?.clearMode ?? false) && theme.id !== "transparent" && theme.id !== "windows-dark" && (theme.usesGlassShader || (bulgeOn && !islands));
  // Extra docks paint the theme's surface unless « Verre liquide sur tous les écrans » gives them their own capture.
  // Snapshot mode (« Visible dans les captures ») has none for them (extra_loop): waiting for a frame left them on the
  // CSS fallback, without the shader and its bulge.
  const liveHere = !isExtraDock || ((settings?.glassAllMonitors ?? false) && !(settings?.captureVisible ?? false));
  const glass = glassWanted && (liveHere || !islands);
  const solid = theme.usesGlassShader && liveHere ? undefined : theme.surface;
  const music = useAmbientColors(settings?.musicAmbiance ?? false);
  // Pure OLED Black and the app-icon themes: the shader keeps the bulge but paints the bar flat in theme.surface
  // (the icon's tile colour), with no tint, rim, glint or haze that would shift it.
  const flat = theme.id === "black" || APP_ICON_THEMES.includes(theme.id);
  // Cover-art colours while music plays (Ambiance Musique), the chosen glass tint otherwise.
  // Flat themes take no glass tint; with Ambiance Musique the cover colours glow over their tile (CSS .lb-ambient),
  // the shader still paints the tile flat.
  const ambient = flat ? (music.length > 0 ? music : GLASS_TINTS.clear) : music.length > 0 ? music : (GLASS_TINTS[settings?.glassTint ?? "clear"] ?? GLASS_TINTS.clear);
  // Inverted on purpose (user request): the slider at 50 % gives the 200 % effect and the reverse; the label is unchanged.
  const refraction = 1 / Math.min(2, Math.max(0.5, settings?.glassRefraction ?? 1));
  const frost = useMemo(() => {
    const preset = frostPreset(settings?.theme, settings?.glassFrostLevel);
    const pure = flat ? { rim: 0, pure: 1 } : {};
    // « Contour » off: no specular rim line round the glass either.
    const rim = settings?.barOutline === false || islands ? { rim: 0 } : {};
    return { ...preset, refraction: preset.refraction * refraction, ...pure, ...rim };
  }, [settings?.theme, settings?.glassFrostLevel, refraction, flat, settings?.barOutline, islands]);
  // Settings › Apparence dial; cards stay concentric (radius − padding − 1, never below 8).
  // Never rounder than a full capsule: the SDF and the concentric cards both assume r <= height / 2.
  // The islands are a little lower than the pill in the middle.
  const isleInset = ISLE_INSET[size.id] ?? 3;
  const isleHeight = size.height - 2 * isleInset;
  const dockRadius = islands ? Math.min(settings?.dockRadius ?? isleHeight / 2, isleHeight / 2) : full ? 0 : Math.min(settings?.dockRadius ?? size.radius, size.height / 2);
  // Popovers and menus are portalled to <body>: the corner style follows the bar through the root.
  useEffect(() => {
    document.documentElement.dataset.bar = full && !islands ? "full" : "float";
  }, [full, islands]);
  // Build 121: the quiet bar (on unless switched off in Settings, Bar).
  useEffect(() => {
    if (settings?.quietBar === false) delete document.documentElement.dataset.quiet;
    else document.documentElement.dataset.quiet = "";
  }, [settings?.quietBar]);

  useEffect(() => {
    if (clear) setGlassActive(false);
  }, [clear]);

  // Until the first desktop frame the bar wears its theme tint: the dark smoke read as a black bar for a second or
  // two on slow PCs (#10). It comes only when no frame arrives at all (no capture), so the text stays readable.
  const [frameLate, setFrameLate] = useState(false);
  useEffect(() => {
    setFrameLate(false);
    if (!glass || solid) return;
    const t = window.setTimeout(() => setFrameLate(true), FIRST_FRAME_WAIT);
    return () => window.clearTimeout(t);
  }, [glass, solid]);

  // ------------------------------------------------------------ layout load / sync / persist

  useEffect(() => {
    void ipc.getLayout().then((stored) => {
      const clean = sanitizeLayout(stored);
      setLayout(clean);
      if (!stored) void ipc.saveLayout(clean);
    });
    return subscribe("layout:changed", ({ source, layout: next }) => {
      if (source !== getCurrentWindow().label) setLayout(sanitizeLayout(next));
    });
  }, []);

  const persist = useCallback((next: LayoutItem[]) => {
    setLayout(next);
    void ipc.saveLayout(next);
  }, []);

  // Full bar, once per machine: separate volume / battery / network tiles become the one combined
  // status button (Windows 11's quick-settings button), placed where the first of them was. A layout
  // that already has it, or a user who re-adds a separate tile later, is left alone.
  // Not in Islands: trying a style must not change the saved layout.
  useEffect(() => {
    if (!full || islands || vertical || !rawLayout) return;
    const FLAG = "lucent.migrated.statusGroup";
    try {
      if (localStorage.getItem(FLAG)) return;
      localStorage.setItem(FLAG, "1");
    } catch {
      return;
    }
    const separate = new Set(["volume", "battery", "network"]);
    if (rawLayout.some((i) => i.widgetId === "status") || !rawLayout.some((i) => separate.has(i.widgetId))) return;
    let placed = false;
    const next = rawLayout.flatMap((i) => {
      if (!separate.has(i.widgetId)) return [i];
      if (placed) return [];
      placed = true;
      return [{ instanceId: `status-${Date.now().toString(36)}`, widgetId: "status", span: "1x1" } as LayoutItem];
    });
    persist(next);
  }, [full, islands, vertical, rawLayout, persist]);

  // Sticky notes (build 111), asked for by Richard: added once to an existing full bar, just before the right-hand
  // cluster (requested features ship on, existing layout included). Removing it later is respected.
  useEffect(() => {
    if (!full || islands || vertical || !rawLayout) return;
    const FLAG = "lucent.migrated.stickyWidget";
    try {
      if (localStorage.getItem(FLAG)) return;
      localStorage.setItem(FLAG, "1");
    } catch {
      return;
    }
    if (rawLayout.some((i) => i.widgetId === "sticky")) return;
    const item = { instanceId: `sticky-${Date.now().toString(36)}`, widgetId: "sticky", span: "1x1" } as LayoutItem;
    const at = rawLayout.findIndex((i) => RIGHT_ZONE.has(i.widgetId));
    persist(at < 0 ? [...rawLayout, item] : [...rawLayout.slice(0, at), item, ...rawLayout.slice(at)]);
  }, [full, islands, vertical, rawLayout, persist]);

  // ------------------------------------------------------------ liquid glass capture rect

  useEffect(() => {
    if (!glass || !liveHere) return;
    const pill = pillRef.current;
    if (!pill) return;
    let sent: number[] | null = null;
    const report = (force = false) => {
      // Nothing is captured while hidden behind a fullscreen app.
      if (getHub().fullscreen) return;
      // Sliding in / out or snap-dragged, the pill is not where it rests: its transformed box sent a wrong capture
      // rect for up to 2 s. Skipped; `transitionend` reports the resting box.
      if (!new DOMMatrixReadOnly(getComputedStyle(pill).transform).isIdentity) return;
      const dpr = window.devicePixelRatio || 1;
      const r = pill.getBoundingClientRect();
      const next: HitRect = [r.left * dpr, r.top * dpr, r.width * dpr, r.height * dpr];
      // Each new rect forces a full re-capture: sub-4 px jitter is not worth one, the 2 s tick still lands it exactly.
      const last = sent;
      // The 2 s tick only lands sub-4 px moves exactly; an identical rect is not worth an IPC (perf, build 112).
      if (last && next.every((v, i) => (force ? v === last[i] : Math.abs(v - last[i]) < 4))) return;
      sent = next;
      void ipc.setGlassRect(next).catch(() => undefined);
    };
    const settled = (e: TransitionEvent) => {
      if (e.target === pill && e.propertyName === "transform") report();
    };
    const ro = new ResizeObserver(() => report());
    ro.observe(pill);
    report();
    pill.addEventListener("transitionend", settled);
    const off = subscribe("dock:layout", () => window.setTimeout(() => report(), 50));
    const t = window.setInterval(() => !getHub().away && report(true), 2000);
    return () => {
      ro.disconnect();
      pill.removeEventListener("transitionend", settled);
      off();
      window.clearInterval(t);
    };
  }, [glass, liveHere, position, settings?.size]);

  // ------------------------------------------------------------ strip edge fade

  // `.lb-strip[data-fade]` (index.css): a 20 px fade on whichever end still hides widgets, not a hard clip.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => {
      const max = vertical ? el.scrollHeight - el.clientHeight : el.scrollWidth - el.clientWidth;
      const pos = Math.abs(vertical ? el.scrollTop : el.scrollLeft); // RTL scrollLeft runs 0 -> -max
      const fade = `${pos > 1 ? "start " : ""}${max - pos > 1 ? "end" : ""}`.trim();
      if (fade) el.dataset.fade = fade;
      else delete el.dataset.fade;
    };
    // Past the bar's max width the strip stops growing, so its items are watched too (a widget widening inside it).
    const ro = new ResizeObserver(update);
    const watch = () => {
      ro.disconnect();
      ro.observe(el);
      for (const child of el.children) ro.observe(child);
    };
    const mo = new MutationObserver(watch);
    mo.observe(el, { childList: true });
    el.addEventListener("scroll", update, { passive: true });
    watch();
    return () => {
      ro.disconnect();
      mo.disconnect();
      el.removeEventListener("scroll", update);
    };
  }, [vertical]);

  // ------------------------------------------------------------ wheel -> horizontal scroll with inertia

  const onWheel = (e: React.WheelEvent) => {
    const el = scrollRef.current;
    if (!el) return;
    const axis = vertical ? "scrollTop" : "scrollLeft";
    const max = vertical ? el.scrollHeight - el.clientHeight : el.scrollWidth - el.clientWidth;
    if (max <= 1) return;
    const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
    const base = scrollTarget.current ?? el[axis];
    scrollTarget.current = clamp(base + delta, 0, max);
    if (scrollAnim.current) return;
    const step = () => {
      const target = scrollTarget.current;
      if (target === null) {
        scrollAnim.current = 0;
        return;
      }
      const diff = target - el[axis];
      if (Math.abs(diff) < 0.5) {
        el[axis] = target;
        scrollTarget.current = null;
        scrollAnim.current = 0;
        return;
      }
      el[axis] += diff * 0.2;
      scrollAnim.current = requestAnimationFrame(step);
    };
    scrollAnim.current = requestAnimationFrame(step);
  };

  // ------------------------------------------------------------ pointer: reorder & edge snap

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || drag) return;
    const target = e.target as HTMLElement;
    if (target.closest("input, textarea, [data-no-drag]")) return;
    // An app icon moves on its own (PinnedRunningApps); a vertical pull on it still snaps the dock.
    const itemEl = target.closest("[data-app-id]") ? null : target.closest<HTMLElement>("[data-instance]");
    pending.current = { x: e.clientX, y: e.clientY, pointerId: e.pointerId, itemId: itemEl?.dataset.instance ?? null, started: false, release: null };
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const p = pending.current;
    // A side dock is placed from Settings / the menu: no reorder or edge-snap drags there.
    if (!p || !layout || vertical) return;
    // No button down: the release went elsewhere. Cancel instead of letting a hover start (or keep) a drag.
    if ((e.buttons & 1) === 0) {
      if (p.started) finishPointer();
      else pending.current = null;
      return;
    }
    const dx = e.clientX - p.x;
    const dy = e.clientY - p.y;

    if (!p.started) {
      const horizontal = Math.abs(dx) > 6 && Math.abs(dx) > Math.abs(dy) * 1.2;
      const vertical = Math.abs(dy) > 12 && Math.abs(dy) > Math.abs(dx);
      if (!horizontal && !vertical) return;
      p.started = true;
      // A drag whose pointerup never reaches the pill (capture lost, window blurred) still ends.
      p.release = pushDragCapture((ev) => finishRef.current(ev instanceof PointerEvent ? ev : undefined));
      pillRef.current?.setPointerCapture(e.pointerId);
      const tearable = vertical && p.itemId && layout.find((it) => it.instanceId === p.itemId)?.widgetId === "media";
      if (tearable && p.itemId) {
        setDrag({ kind: "tear", id: p.itemId, dx, dy, x: e.clientX, y: e.clientY });
      } else if (horizontal && p.itemId) {
        const shown = layout.flatMap((it) => {
          const rect = itemRefs.current.get(it.instanceId)?.getBoundingClientRect();
          return rect && rect.width > 0 ? [{ id: it.instanceId, rect }] : [];
        });
        const from = shown.findIndex((it) => it.id === p.itemId);
        if (from < 0) {
          p.release();
          pending.current = null;
          return;
        }
        setDrag({ kind: "reorder", id: p.itemId, ids: shown.map((it) => it.id), from, to: from, dx, rects: shown.map((it) => it.rect), settling: false });
      } else if (vertical) {
        setDrag({ kind: "snap", dy, screenY: e.screenY });
      } else {
        // Horizontal drag on the pill background: nothing to reorder.
        p.release();
        pending.current = null;
      }
      return;
    }

    setDrag((d) => {
      if (!d) return d;
      if (d.kind === "snap") return { ...d, dy, screenY: e.screenY };
      if (d.kind === "tear") return { ...d, dx, dy, x: e.clientX, y: e.clientY };
      if (d.settling) return d;
      const dragged = d.rects[d.from];
      const center = dragged.left + dragged.width / 2 + dx;
      // Items before the dragged one in layout order: left of it in LTR, right of it in RTL.
      const rtl = isRtl();
      let to = 0;
      d.rects.forEach((r, i) => {
        const mid = r.left + r.width / 2;
        if (i !== d.from && (rtl ? mid > center : mid < center)) to += 1;
      });
      return { ...d, dx, to };
    });
  };

  // No event: the drag was cut short (window blur, watchdog); it is cancelled rather than dropped somewhere.
  const finishPointer = (e?: { pointerId: number; screenX: number; screenY: number }) => {
    const p = pending.current;
    pending.current = null;
    if (!p?.started) return;
    swallowNextClick();
    try {
      if (e) pillRef.current?.releasePointerCapture(e.pointerId);
    } catch {
      /* capture already released */
    }
    const current = drag;
    if (current?.kind === "tear") {
      setDrag(null);
      p.release?.();
      if (e && Math.abs(current.dy) > TEAR_DISTANCE) {
        // Open under the cursor, kept above the bottom drop zone so it does not dock straight back.
        const dpr = window.devicePixelRatio || 1;
        const y = Math.min(e.screenY - 30, window.screen.height - 320);
        setMiniPlayerSpot((e.screenX - 165) * dpr, y * dpr);
        void broadcast("miniplayer:detach", null);
      }
      return;
    }
    if (current?.kind === "snap") {
      setDrag(null);
      p.release?.();
      if (e && Math.abs(current.dy) > 40) void ipc.snapDockToCursor().catch(() => undefined);
      return;
    }
    if (current?.kind === "reorder" && layout) {
      const { ids, from, to, rects } = current;
      const width = rects[from].width;
      // Moving toward the screen's right: the item ends flush with the target's right edge.
      const rightward = isRtl() ? to < from : to > from;
      const finalLeft = to === from ? rects[from].left : rightward ? rects[to].right - width : rects[to].left;
      setDrag({ ...current, dx: finalLeft - rects[from].left, settling: true });
      window.setTimeout(() => {
        // Only the shown tiles change places; the others keep their slot.
        const slots = ids.map((id) => layout.findIndex((it) => it.instanceId === id));
        const items = slots.map((i) => layout[i]);
        const [moved] = items.splice(from, 1);
        items.splice(to, 0, moved);
        const next = [...layout];
        slots.forEach((slot, i) => (next[slot] = items[i]));
        setInstant(true);
        setDrag(null);
        if (from !== to && !slots.includes(-1)) persist(next);
        requestAnimationFrame(() => requestAnimationFrame(() => setInstant(false)));
        p.release?.();
      }, 190);
      return;
    }
    p.release?.();
    setDrag(null);
  };
  finishRef.current = finishPointer;

  const itemStyle = (id: string): CSSProperties => {
    // The tile stays in place, faded: the bar's scroller would clip it once out; the ghost below follows the cursor.
    if (drag?.kind === "tear" && id === drag.id) return { opacity: 0.35, transition: "opacity 120ms ease" };
    if (!drag || drag.kind !== "reorder") return { transition: instant ? "none" : SPRING };
    if (id === drag.id) {
      return {
        transform: `translateX(${drag.dx}px) scale(${drag.settling ? 1 : 1.04})`,
        transition: drag.settling ? "transform 180ms cubic-bezier(0.2, 0.8, 0.2, 1)" : "none",
        zIndex: 10,
        filter: drag.settling ? undefined : "drop-shadow(0 6px 14px rgba(0,0,0,0.35))",
      };
    }
    // Neighbours make room toward the dragged item's old slot: leftward in LTR, rightward in RTL.
    const index = drag.ids.indexOf(id);
    const shift = (drag.rects[drag.from].width + size.gap) * (isRtl() ? -1 : 1);
    let offset = 0;
    if (drag.from < drag.to && index > drag.from && index <= drag.to) offset = -shift;
    if (drag.from > drag.to && index >= drag.to && index < drag.from) offset = shift;
    return { transform: `translateX(${offset}px)`, transition: SPRING };
  };

  // ------------------------------------------------------------ context menu

  const menuItems = (instanceId: string | null): MenuItem[] => {
    const items: MenuItem[] = [];
    const inst = instanceId ? layout?.find((l) => l.instanceId === instanceId) : undefined;
    const def = inst ? getWidget(inst.widgetId) : undefined;
    if (inst && def && layout) {
      const name = widgetName(def, i18n);
      if (def.sizes.length > 1) {
        items.push({
          id: "size",
          label: t("menu.widgetSize", { name }),
          icon: Maximize2,
          submenu: [undefined, ...def.sizes].map((s: Span | undefined, i) => ({
            id: `size-${s ?? "auto"}`,
            label: s ? `Always ${s}` : `Automatic (now ${itemRefs.current.get(inst.instanceId)?.dataset.size ?? spanIn(inst, barContext)})`,
            checked: inst.always === s,
            separatorBefore: i === 1,
            onSelect: () => persist(layout.map((l) => (l.instanceId === inst.instanceId ? withAlways(l, s) : l))),
          })),
        });
      }
      // An AI tile with more limits than its two rows: which two.
      const tiers = (def.providerId && (getHub().providers[def.providerId]?.data as Partial<AiUsageData> | null | undefined)?.tiers) || [];
      const pairs = rowPairs(tiers);
      if (pairs.length > 0) {
        const now = barTiers(tiers, inst.rows).slice(0, 2);
        const label = (tier: UsageTier) => i18n.td(`tier.${tier.key}`, tier.label);
        items.push({
          id: "limits",
          label: `${name} shows`,
          icon: Gauge,
          submenu: pairs.map(([a, b]) => ({
            id: `limits-${a.key}-${b.key}`,
            label: `${label(a)} and ${label(b)}`,
            checked: now.includes(a) && now.includes(b),
            onSelect: () => persist(layout.map((l) => (l.instanceId === inst.instanceId ? { ...l, rows: [a.key, b.key] } : l))),
          })),
        });
      }
      // The smallest size has room for one limit: which one.
      const codex = def.providerId === "claude" ? (getHub().providers.chatgpt?.data as Partial<AiUsageData> | null | undefined) : undefined;
      const codexToo = codex?.provider === "Codex" && !!codex.tiers?.length;
      if (tiers.length + (codexToo ? 1 : 0) > 1 && def.sizes.includes("1x1") && (!inst.always || inst.always === "1x1")) {
        const pick = (small: string | undefined) => persist(layout.map((l) => (l.instanceId === inst.instanceId ? { ...l, small } : l)));
        // Opus has no limit of its own on most plans: it counts towards the weekly one.
        const opusInWeekly = def.providerId === "claude" && !tiers.some((tier) => /opus/i.test(tier.label));
        const options = tiers.map((tier) => ({ key: tier.key, label: i18n.td(`tier.${tier.key}`, tier.label) + (opusInWeekly && tier.key === "seven_day" ? " (includes Opus)" : "") }));
        if (codexToo) options.push({ key: CODEX, label: "Codex" });
        const known = options.some((o) => o.key === inst.small);
        items.push({
          id: "small",
          label: `${name} at 1x1 shows`,
          icon: Gauge,
          submenu: [
            { id: "small-auto", label: "Automatic (the fullest)", checked: !known, onSelect: () => pick(undefined) },
            ...options.map((o, i) => ({ id: `small-${o.key}`, label: o.label, checked: inst.small === o.key, separatorBefore: i === 0, onSelect: () => pick(o.key) })),
          ],
        });
      }
      if (full && inst.widgetId === "cpu") {
        const on = cpuExtras(inst);
        items.push({
          id: "readings",
          label: `${name} also shows`,
          icon: Gauge,
          submenu: CPU_EXTRAS.map(({ key, label }) => ({
            id: `reading-${key}`,
            label,
            checked: on.includes(key),
            keepOpen: true,
            onSelect: () => persist(layout.map((l) => (l.instanceId === inst.instanceId ? { ...l, rows: on.includes(key) ? on.filter((k) => k !== key) : [...on, key] } : l))),
          })),
        });
      }
      if (inst.widgetId === "media") {
        const now = settings?.musicHideMinutes ?? 5;
        items.push({
          id: "music-hide",
          label: "Hide when paused",
          icon: Clock,
          submenu: MUSIC_HIDE.map((m) => ({
            id: `music-hide-${m}`,
            label: m ? `After ${m} minute${m === 1 ? "" : "s"}, unless a music app is open` : "Never",
            checked: now === m,
            separatorBefore: m === 0,
            onSelect: () => void patchSettings((s) => ({ ...s, musicHideMinutes: m })),
          })),
        });
      }
      const showIn = (only: LayoutItem["only"]) => persist(layout.map((l) => (l.instanceId === inst.instanceId ? { ...l, only } : l)));
      items.push({
        id: "context",
        label: "Show",
        icon: Layers,
        submenu: [
          { id: "ctx-always", label: "Always", checked: !inst.only, onSelect: () => showIn(undefined) },
          { id: "ctx-desk", label: "At the desk only", checked: inst.only === "desk", onSelect: () => showIn("desk") },
          { id: "ctx-away", label: "Away from the desk only", checked: inst.only === "away", onSelect: () => showIn("away") },
        ],
      });
      items.push({
        id: "remove",
        label: t("menu.removeWidget", { name }),
        icon: Trash2,
        danger: true,
        onSelect: () => persist(layout.filter((l) => l.instanceId !== inst.instanceId)),
      });
    }
    items.push(
      { id: "add", label: t("menu.addWidgets"), icon: LayoutGrid, separatorBefore: items.length > 0, onSelect: () => void ipc.openWindow("picker") },
      {
        id: "style",
        label: t("menu.style"),
        icon: Palette,
        submenu: THEME_ORDER.map((id) => ({
          id: `theme-${id}`,
          label: t(`theme.${id}.name`),
          checked: settings?.theme === id,
          onSelect: () => void patchSettings((s) => ({ ...s, theme: id })),
        })),
      },
      ...(vertical
        ? []
        : [
            {
              id: "bar-style",
              label: t("settings.barStyle"),
              icon: AppWindow,
              submenu: BAR_STYLES.map((id) => ({
                id: `bar-${id}`,
                label: barStyleName(id, t),
                checked: barStyle(settings) === id,
                onSelect: () => void patchSettings((x) => withBarStyle(x, id)),
              })),
            } satisfies MenuItem,
          ]),
      {
        id: "dock-size",
        label: t("menu.size"),
        icon: Ruler,
        submenu: SIZE_ORDER.map((sz) => ({
          id: `dock-size-${sz}`,
          label: t(`size.${sz}`),
          checked: settings?.size === sz,
          onSelect: () => void patchSettings((s) => ({ ...s, size: sz })),
        })),
      },
      {
        id: "position",
        label: t("menu.position"),
        icon: Layers,
        submenu: [
          { id: "pos-bottom", label: t("menu.bottom"), icon: PanelBottom, checked: position === "bottom", onSelect: () => void ipc.setDockPosition("bottom") },
          { id: "pos-top", label: t("menu.top"), icon: PanelTop, checked: position === "top", onSelect: () => void ipc.setDockPosition("top") },
          { id: "pos-left", label: t("menu.left"), icon: PanelLeft, checked: position === "left", onSelect: () => void ipc.setDockPosition("left") },
          { id: "pos-right", label: t("menu.right"), icon: PanelRight, checked: position === "right", onSelect: () => void ipc.setDockPosition("right") },
        ],
      },
      {
        id: "language",
        label: t("menu.language"),
        icon: Languages,
        submenu: LANGUAGES.map((l) => ({
          id: `lang-${l.id}`,
          label: l.label,
          checked: i18n.lang === l.id,
          onSelect: () => void patchSettings((s) => ({ ...s, language: l.id })),
        })),
      },
      ...(full
        ? [
            {
              id: "bar-extras",
              label: "Bar extras",
              icon: Sparkles,
              submenu: [
                ...(islands ? [] : [{ id: "extra-timeline", label: "Day timeline", checked: settings?.barTimeline !== false, onSelect: () => void patchSettings((s) => ({ ...s, barTimeline: s.barTimeline === false })) }]),
                ...(islands || settings?.barTimeline === false
                  ? []
                  : [
                      {
                        id: "extra-timeline-kinds",
                        label: "Timeline shows",
                        submenu: [
                          ...TIMELINE_KINDS.map((k) => ({
                            id: `timeline-${k.id}`,
                            label: k.label,
                            checked: !(settings?.timelineHide ?? TIMELINE_HIDE).includes(k.id),
                            keepOpen: true,
                            onSelect: () => void patchSettings((s) => ({ ...s, timelineHide: toggleKind(s.timelineHide, k.id) })),
                          })),
                          { id: "timeline-tomorrow", label: "Tomorrow, once today is over", separatorBefore: true, checked: settings?.timelineTomorrow !== false, keepOpen: true, onSelect: () => void patchSettings((s) => ({ ...s, timelineTomorrow: s.timelineTomorrow === false })) },
                          { id: "timeline-calendars", label: "Choose calendars…", separatorBefore: true, onSelect: () => openSettings("calendar") },
                        ],
                      },
                    ]),
                { id: "extra-glow", label: "Edge glow", checked: settings?.edgeGlow !== false, onSelect: () => void patchSettings((s) => ({ ...s, edgeGlow: s.edgeGlow === false })) },
                { id: "extra-notifications", label: "Notifications", checked: bell, onSelect: () => void patchSettings((s) => ({ ...s, barNotifications: s.barNotifications === false })) },
                { id: "context-auto", label: `Context: automatic (now ${barContext === "desk" ? "desk" : "away"})`, separatorBefore: true, checked: (settings?.barContext ?? "auto") === "auto", onSelect: () => void patchSettings((s) => ({ ...s, barContext: "auto" })) },
                { id: "context-desk", label: "Context: at the desk", checked: settings?.barContext === "desk", onSelect: () => void patchSettings((s) => ({ ...s, barContext: "desk" })) },
                { id: "context-away", label: "Context: away", checked: settings?.barContext === "away", onSelect: () => void patchSettings((s) => ({ ...s, barContext: "away" })) },
                { id: "extra-call-private", separatorBefore: true, label: "Private on the shared screen (automatic)", checked: settings?.privateInCalls !== false, onSelect: () => void patchSettings((s) => ({ ...s, privateInCalls: s.privateInCalls === false })) },
                { id: "extra-presenting", label: "Presenting mode (Ctrl+Alt+Shift+P)", checked: presenting, onSelect: () => void ipc.setPresenting(!presenting) },
                {
                  id: "extra-meeting",
                  label: meeting?.manual === null || !meeting ? "Meeting mode (automatic)" : "Meeting mode (set by hand)",
                  checked: meeting?.on ?? false,
                  onSelect: () => setMeeting(!(meeting?.on ?? false)),
                },
                // Window layouts (build 135): one saved arrangement per context; restoring moves open windows only.
                { id: "windows-save", separatorBefore: true, label: `Windows: remember this arrangement (${barContext === "desk" ? "desk" : "away"})`, onSelect: () => windowLayout("save") },
                { id: "screens-save", label: `Screens: remember brightness and contrast (${barContext === "desk" ? "desk" : "away"})`, onSelect: () => screenProfile("save") },
                { id: "screens-restore", label: `Screens: put them back (${barContext === "desk" ? "desk" : "away"})`, onSelect: () => screenProfile("restore") },
                { id: "windows-restore", label: `Windows: put them back (${barContext === "desk" ? "desk" : "away"})`, onSelect: () => windowLayout("restore") },
              ],
            } satisfies MenuItem,
          ]
        : []),
      { id: "automations", label: t("menu.automations"), icon: Zap, onSelect: () => openSettings("automations") },
      { id: "settings", label: t("menu.settings"), icon: SettingsIcon, onSelect: () => openSettings("general") },
      // The snapshot is taken now, before Settings opens over the dock's state.
      { id: "report", label: t("report.title"), icon: Bug, onSelect: () => void ipc.openBugReport() },
      { id: "quit", label: t("menu.quit"), icon: Power, danger: true, separatorBefore: true, onSelect: () => void ipc.restoreTaskbarAndQuit() },
    );
    return items;
  };

  const positionRef = useRef(position);
  positionRef.current = position;
  // The glass capsule swells over the hovered icon only while the shader is live; elsewhere the
  // icons must fit the rigid capsule.
  const bulgeRef = useRef(0);
  bulgeRef.current = glass && glassActive && bulgeOn ? GLASS_BULGE : 0;
  useEffect(() => {
    const pill = pillRef.current;
    if (!pill) return;
    return attachMagnifier(pill, {
      edge: () => positionRef.current,
      bulge: () => bulgeRef.current,
      label: magLabelRef.current,
      offset: glideOffset,
      onActiveChange: (active) => {
        magnifying.current = active;
        syncHeadroom();
      },
    });
  }, []);

  const onContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    const itemEl = (e.target as HTMLElement).closest<HTMLElement>("[data-instance]");
    setMenu({ x: e.clientX, y: e.clientY, instanceId: itemEl?.dataset.instance ?? null });
  };

  // ------------------------------------------------------------ render

  const hidden = fullscreen;
  // « Windows 11 dark »: the real taskbar acrylic (DWM, behind the bar) follows the capsule; none otherwise.
  const [acrylicDeferred, setAcrylicDeferred] = useState(false);
  const acrylic = theme.id === "windows-dark" && !clear && !hidden && settings?.acrylicBackdrop !== false;
  // Islands: a tile dragged along the bar takes its surface with it. The shader's cut follows each frame; the acrylic
  // window does not (a new region per frame), so it is put away and the tiles are plain dark meanwhile.
  const reordering = useRef(false);
  reordering.current = islands && drag?.kind === "reorder";
  const acrylicShown = acrylic && !reordering.current;
  useLayoutEffect(() => {
    if (islands) moveSurfaces.current();
  }, [islands, drag]);
  // Islands: the shader's picture is cut to the capsules, also while they glide.
  useEffect(() => {
    const pill = pillRef.current;
    if (!islands || !glass || !pill) return;
    let frame = 0;
    let last = "";
    const cut = () => {
      frame = 0;
      const canvas = pill.querySelector<HTMLElement>(":scope > canvas");
      const scale = new DOMMatrixReadOnly(getComputedStyle(pill).transform).a || 1;
      if (!canvas) return;
      const c = canvas.getBoundingClientRect();
      const boxes = isleBoxes(pill).map((b) => ({ x: (b.x - c.x) / scale, y: (b.y - c.y) / scale, w: b.w / scale, h: b.h / scale }));
      const next = isleClip(boxes, (b) => Math.min(dockRadius + (b.h > isleHeight + 1 ? isleInset : 0), b.h / 2), 0, 0);
      if (next !== last) canvas.style.clipPath = last = next;
      if (gliding() || reordering.current) frame = requestAnimationFrame(cut);
    };
    const ask = () => void (frame ||= requestAnimationFrame(cut));
    moveSurfaces.current = ask;
    cut();
    const strip = scrollRef.current;
    strip?.addEventListener("scroll", ask, { passive: true });
    pill.addEventListener("transitionend", ask);
    return () => {
      cancelAnimationFrame(frame);
      moveSurfaces.current = () => undefined;
      strip?.removeEventListener("scroll", ask);
      pill.removeEventListener("transitionend", ask);
      pill.querySelector<HTMLElement>(":scope > canvas")?.style.removeProperty("clip-path");
    };
  }, [islands, glass, dockRadius, isleHeight, isleInset]);
  useEffect(() => {
    const pill = pillRef.current;
    if (!acrylicShown || !pill) {
      void ipc.setBarBackdrop([], window.innerWidth, 0).catch(() => undefined);
      return;
    }
    let last = "";
    const send = () => {
      if (document.hidden) return;
      const r = pill.getBoundingClientRect();
      const rects: HitRect[] = islands ? isleBoxes(pill).map((b) => [b.x + 1, b.y + 1, b.w - 2, b.h - 2]) : [[r.left, r.top, r.width, r.height]];
      const key = JSON.stringify([rects, window.innerWidth, dockRadius]);
      if (key === last) return;
      last = key;
      void ipc
        .setBarBackdrop(rects, window.innerWidth, islands ? Math.max(0, dockRadius - 1) : dockRadius)
        .then((applied) => {
          // Put off (Windows settling): ask again on the next tick, plain dark bar meanwhile.
          if (!applied) last = "";
          setAcrylicDeferred(!applied);
        })
        .catch(() => (last = ""));
    };
    const ro = new ResizeObserver(send);
    ro.observe(pill);
    window.addEventListener("resize", send);
    // Islands move one by one; a window region is not worth cutting again for every step of a scroll.
    let soon = 0;
    const later = () => {
      window.clearTimeout(soon);
      soon = window.setTimeout(send, 60);
    };
    const strip = scrollRef.current;
    if (islands) {
      moveSurfaces.current = later;
      strip?.addEventListener("scroll", later, { passive: true });
    }
    // Transitions (size, position) that no observer reports.
    const tick = window.setInterval(() => !getHub().away && send(), 1000);
    send();
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", send);
      window.clearInterval(tick);
      window.clearTimeout(soon);
      if (islands) {
        moveSurfaces.current = () => undefined;
        strip?.removeEventListener("scroll", later);
      }
      void ipc.setBarBackdrop([], window.innerWidth, 0).catch(() => undefined);
    };
  }, [acrylicShown, dockRadius, islands]);
  // The acrylic is held back while Windows settles after an unlock or a monitor change: a plain dark bar meanwhile.
  const [acrylicHeld, setAcrylicHeld] = useState(false);
  useEffect(() => {
    void ipc.barBackdropHeld().then(setAcrylicHeld).catch(() => undefined);
    const off = ipc.onBackdropHeld(setAcrylicHeld);
    return () => void off.then((f) => f());
  }, []);
  const snapDy = drag?.kind === "snap" ? drag.dy : 0;
  const ambientVars = Object.fromEntries([0, 1, 2].map((i) => [`--lb-amb-${i + 1}`, ambient[i] ?? ambient[0] ?? "transparent"]));
  const timelineStrip = full && !islands && !vertical && settings?.barTimeline !== false;
  const pillStyle: CSSProperties = {
    ...ambientVars,
    ["--lb-radius" as string]: `${dockRadius}px`,
    // Full-width bar: Windows 11 metrics (flush bar, 6 px tiles); floating dock: concentric with its radius.
    ["--lb-card-radius" as string]: islands ? `${Math.max(6, dockRadius - size.padding + isleInset)}px` : full ? "6px" : `${concentric(dockRadius, size.padding)}px`,
    // Side dock: 25 % thicker than the preset (square tiles and icons grow with it; Large = 72.5 px, inside
    // the backend's 80 px VERTICAL_THICKNESS column).
    // Full-width bar: Windows' own icon sizes (FULL_BAR_ICON) in buttons 20 px wider, the same 4 px gap between
    // every item, 8 px from the screen edges. The floating dock keeps its own, larger metrics.
    ...(full && !vertical && {
      ["--lb-icon" as string]: `${FULL_BAR_ICON[size.id] ?? Math.round(size.height / 2)}px`,
      ["--lb-app-slot" as string]: "calc(var(--lb-icon) + 20px)",
      ["--lb-gap" as string]: islands ? `${ISLE_GAP}px` : "4px",
      ["--lb-padding-x" as string]: "8px",
    }),
    ...(islands && { ["--lb-isle-inset" as string]: `${isleInset - size.padding}px`, ["--lb-isle-more" as string]: `${isleInset}px`, ["--lb-isle-gap" as string]: `${edgeGap}px` }),
    // The day timeline's own strip on the screen-centre side (TIMELINE_STRIP in settings.rs): the bar is that much
    // taller and the icon row keeps equal margins below it.
    ...(timelineStrip && {
      ["--lb-height" as string]: `${size.height + TIMELINE_STRIP}px`,
      ["--lb-strip" as string]: `${TIMELINE_STRIP}px`,
    }),
    ...(vertical && { ["--lb-height" as string]: `${size.height * SIDE_SCALE}px`, ["--lb-icon" as string]: `${Math.round(size.icon * SIDE_SCALE)}px` }),
    height: vertical ? undefined : "var(--lb-height)",
    width: vertical ? "var(--lb-height)" : full ? "100%" : undefined,
    justifyContent: full ? "center" : undefined,
    padding: vertical
      ? "var(--lb-padding-x) var(--lb-padding)"
      : timelineStrip
        ? position === "bottom"
          ? "calc(var(--lb-padding) + var(--lb-strip)) var(--lb-padding-x) var(--lb-padding)"
          : "var(--lb-padding) var(--lb-padding-x) calc(var(--lb-padding) + var(--lb-strip))"
        : "var(--lb-padding) var(--lb-padding-x)",
    maxWidth: "100%",
    maxHeight: "100%",
    // Exit: quick ease-in sink toward the edge with a soft blur (done before the backend's 300 ms
    // SW_HIDE). Entry: slightly longer rise with a small overshoot, scaled from the docked edge.
    transform: hidden
      ? vertical
        ? `translateX(${position === "right" ? 110 : -110}%) scale(0.94)`
        : `translateY(${position === "bottom" ? 110 : -110}%) scale(0.94)`
      : `translateY(${snapDy}px)`,
    transformOrigin: { bottom: "50% 100%", top: "50% 0%", left: "0% 50%", right: "100% 50%" }[position],
    opacity: hidden ? 0 : 1,
    filter: hidden ? "blur(6px)" : "none",
    transition:
      drag?.kind === "snap"
        ? "none"
        : `${
            hidden
              ? "transform 260ms cubic-bezier(0.4, 0, 1, 1), opacity 220ms ease-in, filter 220ms ease-in"
              : "transform 460ms cubic-bezier(0.22, 1.18, 0.36, 1), opacity 260ms ease-out, filter 320ms ease-out"
          }, background-color 220ms ease, border-color 220ms ease, box-shadow 220ms ease, --lb-amb-1 600ms ease, --lb-amb-2 600ms ease, --lb-amb-3 600ms ease`,
    background: glass ? (glassActive ? "transparent" : solid || !frameLate ? undefined : "rgba(22, 22, 26, 0.72)") : undefined,
    // The shader paints its own rim light; the CSS border is only for the fallback surface.
    borderColor: glass && glassActive ? "transparent" : undefined,
    backdropFilter: theme.usesGlassShader ? "none" : undefined,
  };

  // Islands: the strip under each one, down to the screen edge, is inside the scroller too.
  const footRoom = islands ? Math.max(MAG_HEADROOM, edgeGap + size.padding) : MAG_HEADROOM;
  const snapTarget = drag?.kind === "snap" && Math.abs(drag.dy) > 40 ? edgeForScreenY(drag.screenY) : null;

  // Islands: the middle widgets stand on both sides of the pill (order 2).
  const onBar = (item: LayoutItem) => {
    const def = getWidget(item.widgetId);
    if (!def || settings?.disabledModules?.includes(def.id)) return false;
    if (!shownIn(item, barContext) || (musicRests && item.widgetId === "media")) return false;
    // Crowded full bar: the session dots are the one right-zone widget that steps aside.
    if (full && compact && item.widgetId === "claude-sessions") return false;
    // Islands: the pill in the middle is the Now tile.
    return !(islands && item.widgetId === "now");
  };
  /** Whether the session dots belong on this bar now (a crowded one leaves them out, `compact`). */
  const sessionsTile = (layout ?? []).some((l) => l.widgetId === "claude-sessions" && shownIn(l, barContext)) && !settings?.disabledModules?.includes("claude-sessions");
  const middleIds = (layout ?? []).filter((l) => zoneOrder(l.widgetId) === 2 && onBar(l)).map((l) => l.instanceId);
  const orderOf = (item: LayoutItem) => {
    const zone = zoneOrder(item.widgetId);
    if (!islands || zone !== 2) return zone;
    const at = middleIds.indexOf(item.instanceId);
    return at >= 0 && at < (split ?? 0) ? 1 : 3;
  };
  // The bar's tiles; on the full bar the right zone renders outside the scroller (below), so it never scrolls or clips.
  const tiles = (layout ?? []).flatMap((item) => {
    const def = getWidget(item.widgetId);
    if (!def || !onBar(item)) return [];
    // Side dock: every tile at 1x1; widgets that only exist wide stay in the layout but are not shown.
    const own = spanIn(item, barContext);
    const fitted = full && !item.always ? fit.get(item.instanceId) : undefined;
    const span = fitted && def.sizes.includes(fitted) ? fitted : !vertical || own === "auto" ? own : def.sizes.includes("1x1") ? "1x1" : null;
    if (!span) return [];
    const Component = def.component;
    const node = (
      <div
        key={item.instanceId}
        data-instance={item.instanceId}
        data-widget={item.widgetId}
        data-size={span}
        data-zone={full ? zoneOrder(item.widgetId) : undefined}
        data-island={islands && zoneOrder(item.widgetId) !== 4 ? item.widgetId : undefined}
        data-sensitive={SENSITIVE_WIDGETS.has(item.widgetId) ? "" : undefined}
        ref={(el) => {
          if (el) itemRefs.current.set(item.instanceId, el);
          else itemRefs.current.delete(item.instanceId);
        }}
        className={`relative flex shrink-0 items-center ${vertical ? "w-full justify-center" : "h-full"}`}
        style={full ? { ...itemStyle(item.instanceId), order: orderOf(item) } : itemStyle(item.instanceId)}
      >
        {islands && zoneOrder(item.widgetId) !== 4 && <IsleSurface />}
        <BarZoneProvider value={full ? zoneOrder(item.widgetId) : null}>
          <WidgetBoundary span={span}>
            <Component instance={item} span={span} />
          </WidgetBoundary>
        </BarZoneProvider>
      </div>
    );
    return { zone: zoneOrder(item.widgetId), node };
  });
  const rightTiles = full ? tiles.filter((t) => t.zone === 4) : [];

  const update = useUpdateState();
  // Only the main dock shows it (one click target, not one per monitor).
  const updateShown = !isExtraDock && (update?.state === "ready" || update?.state === "installing");
  return (
    // Full-window wrapper: never a click target itself (only the pill and its flyouts take the pointer).
    <div
      className="pointer-events-none flex h-full w-full justify-center"
      style={{
        alignItems: vertical ? "center" : position === "bottom" ? "flex-end" : "flex-start",
        justifyContent: vertical ? (position === "left" ? "flex-start" : "flex-end") : undefined,
        paddingBottom: position === "bottom" ? edgeGap : 0,
        paddingTop: position === "top" ? edgeGap : 0,
        paddingLeft: position === "left" ? edgeGap : 0,
        paddingRight: position === "right" ? edgeGap : 0,
      }}
    >
      <div
        ref={pillRef}
        className={`lb-pill pointer-events-auto relative flex items-center${vertical ? " flex-col" : ""}${clear ? " lb-clear" : ""}${acrylic && (acrylicHeld || acrylicDeferred || !acrylicShown) ? " lb-acrylic-held" : ""}`}
        data-orient={vertical ? "vertical" : undefined}
        data-full={full ? position : undefined}
        data-isles={islands ? (glass && glassActive ? "glass" : acrylic ? "acrylic" : "solid") : undefined}
        data-outline={settings?.barOutline === false ? "off" : undefined}
        data-ambient={ambient.length > 0 ? "on" : "off"}
        data-glass={glass && glassActive ? (solid ? "solid" : "live") : undefined}
        style={pillStyle}
        onWheel={onWheel}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={finishPointer}
        onPointerCancel={finishPointer}
        onContextMenu={onContextMenu}
      >
        {glass && (
          <LiquidGlassCanvas
            key={solid ? "solid" : "live"}
            radius={dockRadius}
            frost={frost}
            ambient={flat ? GLASS_TINTS.clear : solid ? music : ambient}
            tintFill={music.length > 0 ? 0 : 1}
            bulge={bulgeOn && !islands}
            solid={solid}
            onActiveChange={setGlassActive}
          />
        )}
        {/* Ambiance Musique: diffuse cover-tinted light inside the bar (fades out with no music). */}
        <div aria-hidden className="lb-ambient" />
        {full && !islands && <BarEdge position={position} />}
        {full && !vertical && <DropVerbs />}
        <div
          ref={headroomRef}
          aria-hidden
          className={`pointer-events-none absolute ${vertical ? "inset-y-0" : "inset-x-0"}`}
          // Toward the screen centre only: below a bottom dock it covered the strip down to the screen edge, where
          // nothing of ours is drawn and a maximized browser keeps its video controls.
          style={{ [position]: 0, [INNER_SIDE[position]]: -MAG_HEADROOM }}
        />
        {islands ? (
          <>
            <div ref={spareBefore} aria-hidden className="lb-isle-spare" style={{ flexBasis: Math.max(0, centerShift) }} />
            <div data-island="start" className="relative flex h-full shrink-0 items-center">
              <IsleSurface />
              <WindowsButton />
            </div>
          </>
        ) : (
          <WindowsButton />
        )}
        <LiveIsland position={position} />
        <div ref={magLabelRef} className="lb-mag-label" style={position === "bottom" ? { bottom: `calc(100% + ${MAG_HEADROOM}px)` } : { top: `calc(100% + ${MAG_HEADROOM}px)` }} />
        {/* Vertical headroom inside the horizontal scroller so magnified icons are not clipped. */}
        <div
          ref={scrollRef}
          className={`lb-strip lb-noscroll relative flex items-center ${vertical ? "min-h-0 flex-col overflow-y-auto" : "min-w-0 overflow-x-auto"}${full && !islands ? " flex-1" : ""}`}
          style={
            vertical
              ? { gap: "var(--lb-gap)", width: `calc(100% + ${2 * MAG_HEADROOM}px)`, paddingInline: MAG_HEADROOM, marginInline: -MAG_HEADROOM }
              : {
                  gap: "var(--lb-gap)",
                  height: `calc(100% + ${MAG_HEADROOM + footRoom}px)`,
                  [position === "bottom" ? "paddingTop" : "paddingBottom"]: MAG_HEADROOM,
                  [position === "bottom" ? "marginTop" : "marginBottom"]: -MAG_HEADROOM,
                  [position === "bottom" ? "paddingBottom" : "paddingTop"]: footRoom,
                  [position === "bottom" ? "marginBottom" : "marginTop"]: -footRoom,
                  ...(islands && { overflowY: "hidden" }),
                }
          }
        >
          {tiles.filter((t) => !full || t.zone !== 4).map((t) => t.node)}
          {islands && (
            <div
              key={PILL_ID}
              data-instance={PILL_ID}
              data-widget="now"
              data-size={fit.get(PILL_ID) ?? "2x1"}
              data-zone={2}
              data-island="pill"
              data-no-drag
              ref={(el) => {
                if (el) itemRefs.current.set(PILL_ID, el);
                else itemRefs.current.delete(PILL_ID);
              }}
              className="relative flex h-full shrink-0 items-center"
              style={{ order: 2 }}
            >
              <IsleSurface />
              <BarZoneProvider value={2}>
                <WidgetBoundary span={fit.get(PILL_ID) ?? "2x1"}>
                  <CentrePill span={fit.get(PILL_ID) ?? "2x1"} hasMusicTile={(layout ?? []).some((l) => l.widgetId === "media" && shownIn(l, barContext)) && !settings?.disabledModules?.includes("media")} sessions={sessionsTile ? (compact ? "aside" : "tile") : "off"} />
                </WidgetBoundary>
              </BarZoneProvider>
            </div>
          )}
          {full && !islands && (
            <>
              {/* Both grow by the same share from these bases, so the bases' difference is what centres the middle. */}
              <div ref={spareBefore} aria-hidden className="pointer-events-none h-full" style={{ order: 1, flex: `1 1 ${Math.max(0, centerShift)}px` }} />
              <div ref={spareAfter} aria-hidden className="pointer-events-none h-full" style={{ order: 3, flex: `1 1 ${Math.max(0, -centerShift)}px` }} />
            </>
          )}
          {layout && layout.length === 0 && (
            <button className="lb-card flex h-full items-center gap-2 border-none px-4" onClick={() => void ipc.openWindow("picker")}>
              <LayoutGrid size={15} /> {t("dock.addWidgets")}
            </button>
          )}
        </div>
        {full && (presenting || rightTiles.length > 0 || updateShown || bell) && (
          <div ref={rightRef} data-island={islands ? "status" : undefined} className="relative flex h-full shrink-0 items-center" style={islands ? { gap: 4, marginInlineStart: ISLE_GAP } : { gap: "var(--lb-gap)", marginInlineStart: "var(--lb-gap)" }}>
            {islands && <IsleSurface />}
            {updateShown && <UpdateChip />}
            {presenting && (
              <button
                className="lb-presenting-badge lb-focus relative flex h-full shrink-0 items-center gap-1.5 border-none px-2"
                title="Presenting: private tiles are hidden. Click to show them (a screen share hides them again next time)."
                onClick={() => void ipc.presentingOff()}
              >
                <EyeOff size={15} />
                <span className="text-[11.5px] font-semibold">Presenting</span>
              </button>
            )}
            <BarCompactProvider value={compact}>{rightTiles.map((t) => t.node)}</BarCompactProvider>
            {bell && <NotificationsButton />}
            {islands && (
              <div className="lb-isle-end h-full">
                <DesktopStrip />
              </div>
            )}
          </div>
        )}
        {islands && <div ref={spareAfter} aria-hidden className="lb-isle-spare" style={{ flexBasis: Math.max(0, -centerShift) }} />}
        {bell && !full && <NotificationsButton />}
        {/* Thin « show desktop » strip at the end of the bar (right / bottom), like Windows: Windows' own toggle, like Win+D. */}
        <DesktopStrip />
        {drag?.kind === "tear" && <TearGhost x={drag.x} y={drag.y} out={Math.abs(drag.dy) > TEAR_DISTANCE} />}
        {snapTarget && snapTarget !== position && (
          <div
            className="lb-menu pointer-events-none absolute left-1/2 -translate-x-1/2 whitespace-nowrap px-3 py-1.5"
            style={position === "bottom" ? { bottom: "calc(100% + 10px)" } : { top: "calc(100% + 10px)" }}
          >
            {snapTarget === "top" ? t("dock.releaseTop") : t("dock.releaseBottom")}
          </div>
        )}
      </div>
      {searchPalette && (
        <SearchWidget instance={SEARCH_PALETTE} span="1x1" palette={{ anchor: pillRef, onClose: () => setSearchPalette(false) }} />
      )}
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menuItems(menu.instanceId)}
          preferUp={position === "bottom"}
          onClose={() => setMenu(null)}
        />
      )}
    </div>
  );
}
