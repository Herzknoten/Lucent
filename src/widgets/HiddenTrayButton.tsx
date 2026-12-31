// « Afficher les icônes cachées »: one rounded glass tile with a chevron (^ docked at the bottom, v at
// the top), directly left of the clock tile. No tray icon lives in the bar itself; the chevron opens
// a dark frosted card floating 10px above it with every notification-area app, lucent included,
// in a 5-column grid of crisp icons (name tooltip on hover).
//
// Left click opens / restores the app. Right click opens the app's OWN tray menu (its right click,
// posted to its hidden tray window: win32/tray_icons.rs Action::Menu); when the app has no known tray
// host, or with Shift held, lucent's glass menu opens instead (Open · Show on bar · Settings · Quit).
// The Windows taskbar, its tray and its overflow flyout are never shown or clicked.
//
// Pinned icons (settings.trayPinned) sit on the bar right of the chevron, like Windows' visible tray:
// drag an icon out of the card onto the bar to pin it, drag a pinned one back onto the chevron or the
// card to unpin it, or along the strip to reorder. Pointer events, not HTML5 drag and drop (Tauri's
// native drop handler swallows that).

import { AppWindow, ChevronDown, ChevronLeft, ChevronRight, ChevronUp, ExternalLink, Pin, PinOff, Power, Settings, type LucideIcon } from "lucide-react";
import { createPortal } from "react-dom";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { PanelHeader, Popover, placeBeside } from "../components/ui";
import { UsbDriveRows, useUsbDrives } from "./UsbEjectWidget";
import { getHub, useHub } from "../engine/DataHub";
import { useI18n } from "../i18n";
import { useCapture } from "../lib/hitRegions";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { patchSettings, usePreview, useSettings } from "../lib/hooks";
import { useSyncfitTile } from "../lib/syncfit";
import type { TrayAction, TrayIcon, WidgetProps } from "../types/lucent";

const SAMPLE: TrayIcon[] = [
  { id: "s0", name: "Herzbar", exe: "", iconPng: null, isHiddenOverflow: true, isSelf: true },
  { id: "s1", name: "Riot Client", exe: "", iconPng: null, isHiddenOverflow: true, isSelf: false },
  { id: "s2", name: "Discord", exe: "", iconPng: null, isHiddenOverflow: true, isSelf: false },
  { id: "s3", name: "AMD Software", exe: "", iconPng: null, isHiddenOverflow: true, isSelf: false },
];

/** Card geometry: 5 columns of 24px icons, 8px gaps, 10px padding (about half the first 30 / 22 / 22 card). */
// Windows 11's overflow flyout metrics: 16 px glyphs in 36 px hover tiles.
const COLUMNS = 7;
const ICON = 16;
const TILE = 36;
const GAP = 2;
const PAD = 12;
const CARD_WIDTH = COLUMNS * TILE + (COLUMNS - 1) * GAP + 2 * PAD + 2;
/** While the card is open the list is refreshed this often. */
const REFRESH_MS = 3000;


/** While icons are pinned on the bar (card closed) the list is refreshed this often, so a pinned app
 * appears when it starts and disappears when it quits. */
const PINNED_REFRESH_MS = 10_000;
/** Pointer travel before a press becomes a drag. */
const DRAG_SLOP = 5;

/** Last list, so reopening the card is instant. */
let lastIcons: TrayIcon[] = [];

/** The key an icon is pinned under: its exe (without a Store app's version folder, so a pin survives the app's
 * updates) outlives restarts, ids do not. The backend computes it (`key`); a bare lower-cased exe is the fallback. */
export function trayKey(icon: TrayIcon): string {
  return icon.exe ? icon.key || icon.exe.toLowerCase() : `name:${icon.name}`;
}

/** `pinned` after dropping `key` at `index` (a move when it is already pinned). */
export function pinAt(pinned: string[], key: string, index: number): string[] {
  const rest = pinned.filter((k) => k !== key);
  const at = Math.max(0, Math.min(index, rest.length));
  return [...rest.slice(0, at), key, ...rest.slice(at)];
}

const setPinned = (next: (p: string[]) => string[]) => void patchSettings((s) => ({ ...s, trayPinned: next(s.trayPinned ?? []) }));

interface DragState {
  icon: TrayIcon;
  from: "card" | "bar";
  x0: number;
  y0: number;
  x: number;
  y: number;
  active: boolean;
}

function TrayGlyph({ icon, size }: { icon: TrayIcon; size: number }) {
  return icon.iconPng ? (
    <img src={icon.iconPng} alt="" draggable={false} className="lb-tray-glyph" style={{ width: size, height: size }} />
  ) : (
    <AppWindow size={size - 2} color="rgba(255, 255, 255, 0.72)" />
  );
}

interface MenuState {
  icon: TrayIcon;
  /** Anchor: the icon's rect at the time of the right click. */
  rect: DOMRect;
}

function TrayMenu(props: { menu: MenuState; pinned: boolean; onTogglePin: (icon: TrayIcon) => void; onAction: (icon: TrayIcon, action: TrayAction) => void; onClose: () => void }) {
  const { menu, pinned, onTogglePin, onAction, onClose } = props;
  const { t } = useI18n();
  const position = useHub((s) => s.position);
  const ref = useRef<HTMLDivElement | null>(null);
  const width = 228;
  const [style, setStyle] = useState<CSSProperties>({ visibility: "hidden", width });
  useCapture(true);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const h = el.offsetHeight;
    const r = menu.rect;
    const left = Math.min(Math.max(8, r.left + r.width / 2 - width / 2), window.innerWidth - width - 8);
    if (position === "left" || position === "right") {
      setStyle({ ...placeBeside(r, width, h, position), width });
      return;
    }
    const top = position === "bottom" ? Math.max(8, r.top - h - 10) : Math.min(window.innerHeight - h - 8, r.bottom + 10);
    setStyle({ left, top, width });
  }, [menu, position]);

  useEffect(() => {
    const onDown = (e: PointerEvent) => {
      if (ref.current?.contains(e.target as Node)) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    const t0 = window.setTimeout(() => {
      document.addEventListener("pointerdown", onDown, true);
      document.addEventListener("contextmenu", onDown as unknown as EventListener, true);
    }, 0);
    document.addEventListener("keydown", onKey);
    window.addEventListener("blur", onClose);
    return () => {
      window.clearTimeout(t0);
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("contextmenu", onDown as unknown as EventListener, true);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);

  const items: { action: TrayAction; label: string; icon: LucideIcon; danger?: boolean }[] = [
    { action: "open", label: t("tray.open"), icon: ExternalLink },
    { action: "settings", label: t("tray.settings"), icon: Settings },
    ...(menu.icon.canQuit === false ? [] : [{ action: "quit" as const, label: t("tray.quit"), icon: Power, danger: true }]),
  ];

  return createPortal(
    <div
      ref={ref}
      role="menu"
      data-testid="tray-menu"
      className="lb-menu lb-pop fixed z-[100] p-1.5"
      style={{ ...style, borderRadius: "var(--lb-menu-radius)", color: "var(--lb-text)" }}
      onContextMenu={(e) => e.preventDefault()}
      onPointerDown={(e) => e.stopPropagation()}
    >
      <div data-testid="tray-menu-header" className="flex items-center gap-2.5 px-2.5 pb-2 pt-1.5">
        <span className="flex h-6 w-6 shrink-0 items-center justify-center">
          <TrayGlyph icon={menu.icon} size={22} />
        </span>
        <span className="min-w-0 flex-1 truncate font-semibold" title={menu.icon.name}>
          {menu.icon.name}
        </span>
      </div>
      <div className="mx-2 mb-1 h-px" style={{ background: "var(--lb-track)" }} />
      <button
        role="menuitem"
        data-testid="tray-menu-pin"
        className="lb-menu-row flex h-[30px] w-full items-center gap-2.5 rounded-[8px] border-none bg-transparent px-2.5 text-start"
        onClick={() => {
          onClose();
          onTogglePin(menu.icon);
        }}
      >
        {pinned ? <PinOff size={14} className="shrink-0 opacity-80" /> : <Pin size={14} className="shrink-0 opacity-80" />}
        <span className="flex-1 truncate">{pinned ? "Hide from bar" : "Show on bar"}</span>
      </button>
      {items.map((item) => (
        <button
          key={item.action}
          role="menuitem"
          data-testid={`tray-menu-${item.action}`}
          className="lb-menu-row flex h-[30px] w-full items-center gap-2.5 rounded-[8px] border-none bg-transparent px-2.5 text-start"
          style={{ color: item.danger ? "var(--lb-red)" : "inherit" }}
          onClick={() => {
            onClose();
            onAction(menu.icon, item.action);
          }}
        >
          <item.icon size={14} className="shrink-0 opacity-80" />
          <span className="flex-1 truncate">{item.label}</span>
        </button>
      ))}
    </div>,
    document.body,
  );
}

export function HiddenTrayButton({ preview: previewProp }: WidgetProps) {
  const { t } = useI18n();
  const preview = usePreview() || Boolean(previewProp);
  const position = useHub((s) => s.position);
  const settings = useSettings();
  const pinned = useMemo(() => settings?.trayPinned ?? [], [settings?.trayPinned]);
  const anchor = useRef<HTMLButtonElement | null>(null);
  const gridRef = useRef<HTMLDivElement | null>(null);
  const stripRef = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [listed, setIcons] = useState<TrayIcon[]>(lastIcons);
  // syncfit's warning icon stays registered while it is hidden, and its warnings are the syncfit tile's while that is
  // on the bar (Richard, 2026-12-23: one icon).
  const syncfitTile = useSyncfitTile();
  const icons = useMemo(() => (syncfitTile ? listed.filter((i) => !/[\\/]SyncFitRecoveryTray\.exe$/i.test(i.exe)) : listed), [listed, syncfitTile]);
  const [loaded, setLoaded] = useState(lastIcons.length > 0);
  const [error, setError] = useState<string | null>(null);
  // Viewport coordinates: the name lives in a portal above the card, so the card never clips it (a single row
  // of icons left no room below a top-row icon) and never scrolls sideways under a long one.
  const [tip, setTip] = useState<{ id: string; x: number; y: number; below: boolean } | null>(null);
  const tipRef = useRef<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const el = tipRef.current;
    if (!el || !tip) return;
    const max = Math.max(8, window.innerWidth - el.offsetWidth - 8);
    el.style.left = `${Math.min(max, Math.max(8, tip.x - el.offsetWidth / 2))}px`;
  }, [tip, listed]);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [drag, setDrag] = useState<DragState | null>(null);
  const dragRef = useRef<DragState | null>(null);
  /** A drag ends with a click on the pressed icon: swallow it. */
  const suppressClick = useRef(false);
  useCapture(Boolean(drag?.active));

  const load = useCallback(() => {
    if (getHub().fullscreen) return Promise.resolve();
    return ipc
      .getTrayIcons()
      .then((list) => {
        // The same answer (nearly always) draws nothing again.
        if (JSON.stringify(lastIcons) !== JSON.stringify(list)) lastIcons = list;
        setIcons(lastIcons);
        setLoaded(true);
      })
      .catch((e) => setError(errorMessage(e)));
  }, []);

  // Warm once so the first open is instant, then refresh quickly while the card is open, slowly while
  // pinned icons are on the bar.
  useEffect(() => {
    if (preview) return;
    void load();
  }, [preview, load]);
  // An app changed its own icon or text (Awake: gray when off, blue when on, the time left).
  useEffect(() => {
    if (preview) return;
    return subscribe("tray:live", ({ exe, tip, iconPng }) => {
      if (!lastIcons.some((i) => i.exe.toLowerCase() === exe)) return;
      lastIcons = lastIcons.map((i) => (i.exe.toLowerCase() === exe ? { ...i, tip, iconPng: iconPng ?? i.iconPng } : i));
      setIcons(lastIcons);
    });
  }, [preview]);
  const hasPinned = pinned.length > 0;
  useEffect(() => {
    if (preview || (!open && !hasPinned)) return;
    if (open) void load();
    const timer = window.setInterval(() => !getHub().away && void load(), open ? REFRESH_MS : PINNED_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [preview, open, hasPinned, load]);

  const closeCard = useCallback(() => {
    setOpen(false);
    setTip(null);
  }, []);
  const closeMenu = useCallback(() => setMenu(null), []);
  // Quitting an app shifts focus as its windows close, which would blur the dock and fold the card:
  // keep it open for a moment so the user can quit several apps in a row.
  const holdOpenUntil = useRef(0);
  // USB drives live in this card too: listed under the icons while something is plugged in.
  const usb = useUsbDrives(preview);
  useEffect(() => {
    if (preview) return;
    return subscribe("tray:menu-closed", () => {
      if (holdOpenUntil.current !== Number.POSITIVE_INFINITY) return;
      holdOpenUntil.current = 0;
      closeCard();
    });
  }, [preview, closeCard]);
  const closeCardUnlessQuitting = useCallback(() => Date.now() > holdOpenUntil.current && !dragRef.current?.active && closeCard(), [closeCard]);

  const run = (icon: TrayIcon, action: TrayAction) => {
    if (preview) return;
    setError(null);
    // Held until the quit is done (it can wait QUIT_GRACE = 3 s for the windows), then a little longer.
    if (action === "quit") holdOpenUntil.current = Number.POSITIVE_INFINITY;
    if (icon.isSelf) {
      if (action === "quit") void ipc.restoreTaskbarAndQuit();
      else void ipc.openWindow("settings").catch((e) => setError(errorMessage(e)));
      return;
    }
    ipc
      .trayIconAction(icon.id, action)
      .then((outcome) => {
        if (outcome === "stillOpen") setError(t("tray.stillOpen", { name: icon.name }));
      })
      .catch((e) => setError(`${icon.name} : ${errorMessage(e)}`))
      .finally(() => {
        if (action === "quit") {
          holdOpenUntil.current = Date.now() + 1500;
          void load();
        }
      });
  };

  /** Right click: the app's own tray menu; lucent's menu for lucent itself, with Shift, or when the app has none. */
  const contextMenu = (icon: TrayIcon, rect: DOMRect, shift: boolean) => {
    setTip(null);
    if (preview) return;
    if (icon.isSelf || shift) {
      setMenu({ icon, rect });
      return;
    }
    // The app's menu takes the focus, which would fold the card at once and leave the menu floating
    // alone: hold the card open under it until the menu is dismissed (tray:menu-closed), as Windows does.
    const fromCard = open;
    if (fromCard) holdOpenUntil.current = Number.POSITIVE_INFINITY;
    ipc.trayIconMenu(icon.id).catch(() => {
      if (fromCard) holdOpenUntil.current = 0;
      setMenu({ icon, rect });
    });
  };

  const togglePin = (icon: TrayIcon) => {
    const key = trayKey(icon);
    setPinned((p) => (p.includes(key) ? p.filter((k) => k !== key) : [...p, key]));
  };

  const list = preview ? SAMPLE : icons;
  const byKey = useMemo(() => new Map(list.map((i) => [trayKey(i), i])), [list]);
  // Pinned apps that are running, in pinned order; the card keeps the rest (like Windows' overflow).
  const pinnedIcons = useMemo(() => pinned.map((k) => byKey.get(k)).filter((i): i is TrayIcon => Boolean(i)), [pinned, byKey]);
  const pinnedSet = useMemo(() => new Set(pinned), [pinned]);
  const cardIcons = list.filter((i) => !pinnedSet.has(trayKey(i)));
  const vertical = position === "left" || position === "right";

  /** Where along the strip a drop at (x, y) lands: the number of pinned icons before it. */
  const dropIndex = (x: number, y: number, skip: string): number => {
    const strip = stripRef.current;
    if (!strip) return pinned.length;
    let n = 0;
    for (const el of Array.from(strip.querySelectorAll<HTMLElement>("[data-tray-key]"))) {
      if (el.dataset.trayKey === skip) continue;
      const r = el.getBoundingClientRect();
      if (vertical ? y > r.top + r.height / 2 : x > r.left + r.width / 2) n += 1;
    }
    return n;
  };
  const inside = (el: Element | null, x: number, y: number, pad = 0) => {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    return x >= r.left - pad && x <= r.right + pad && y >= r.top - pad && y <= r.bottom + pad;
  };

  const startDrag = (e: React.PointerEvent, icon: TrayIcon, from: DragState["from"]) => {
    if (preview || e.button !== 0) return;
    const d: DragState = { icon, from, x0: e.clientX, y0: e.clientY, x: e.clientX, y: e.clientY, active: false };
    dragRef.current = d;
    setDrag(d);
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* the pointer is already gone */
    }
  };
  const moveDrag = (e: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d) return;
    const active = d.active || Math.hypot(e.clientX - d.x0, e.clientY - d.y0) > DRAG_SLOP;
    const next = { ...d, x: e.clientX, y: e.clientY, active };
    if (active && !d.active) setTip(null);
    dragRef.current = next;
    setDrag(next);
  };
  const endDrag = (e: React.PointerEvent) => {
    const d = dragRef.current;
    dragRef.current = null;
    setDrag(null);
    if (!d?.active) return;
    suppressClick.current = true;
    window.setTimeout(() => (suppressClick.current = false), 0);
    const { clientX: x, clientY: y } = e;
    const key = trayKey(d.icon);
    const card = document.querySelector('[data-testid="tray-card"]');
    const overStrip = inside(stripRef.current, x, y, 12) || inside(anchor.current?.parentElement ?? null, x, y, 4);
    if (d.from === "card") {
      // Anywhere off the card pins it: onto the strip at the drop point, elsewhere at the end.
      if (open && inside(card, x, y)) return;
      setPinned((p) => pinAt(p, key, overStrip && !inside(anchor.current, x, y) ? dropIndex(x, y, key) : p.length));
    } else if (inside(anchor.current, x, y, 2) || (open && inside(card, x, y))) {
      setPinned((p) => p.filter((k) => k !== key));
    } else if (overStrip) {
      setPinned((p) => pinAt(p, key, dropIndex(x, y, key)));
    }
  };
  const dragHandlers = (icon: TrayIcon, from: DragState["from"]) => ({
    onPointerDown: (e: React.PointerEvent) => startDrag(e, icon, from),
    onPointerMove: moveDrag,
    onPointerUp: endDrag,
    onPointerCancel: () => {
      dragRef.current = null;
      setDrag(null);
    },
  });

  // Points where the hidden icons open: toward the screen centre.
  const Chevron = { bottom: ChevronUp, top: ChevronDown, left: ChevronRight, right: ChevronLeft }[position];
  const label = t("tray.showHidden");
  const showTip = (e: React.PointerEvent<HTMLElement>, icon: TrayIcon) => {
    if (dragRef.current?.active) return;
    const r = e.currentTarget.getBoundingClientRect();
    // Above the icon, unless the window's top edge is too close (36 px = the name + its 9 px gap).
    const below = r.top < 36 + 16 * ((icon.tip ?? "").split("\n").length - 1);
    setTip({ id: icon.id, x: r.left + r.width / 2, y: below ? r.bottom : r.top, below });
  };
  const dragging = drag?.active ? trayKey(drag.icon) : null;
  // Read from the list, so a countdown runs on while the pointer rests on its icon.
  const tipIcon = tip && list.find((i) => i.id === tip.id);

  return (
    <div className={`flex h-full shrink-0 items-center gap-[var(--lb-gap,6px)] ${vertical ? "flex-col" : ""}`}>
      <button
        ref={anchor}
        data-testid="tray-chevron"
        className="lb-card lb-tray-chevron lb-focus relative flex h-full shrink-0 items-center justify-center border-none"
        style={{ width: "calc(var(--lb-icon) + 10px)", ["--lb-chevron-nudge" as string]: position === "bottom" ? "-1px" : "1px" }}
        title={error ?? label}
        aria-label={label}
        aria-expanded={open}
        data-drop={dragging && drag?.from === "bar" ? "" : undefined}
        onClick={(e) => {
          e.stopPropagation();
          if (preview) return;
          setMenu(null);
          setOpen((v) => !v);
        }}
      >
        <Chevron size={17} strokeWidth={2.2} className="lb-muted" />
        {error && <span className="absolute end-[5px] top-[6px] h-1.5 w-1.5 rounded-full" style={{ background: "var(--lb-amber)" }} aria-hidden />}
      </button>
      {(pinnedIcons.length > 0 || (dragging && drag?.from === "card")) && (
        <div
          ref={stripRef}
          data-testid="tray-pinned"
          data-no-drag
          className={`lb-card lb-tray-strip flex h-full shrink-0 items-center gap-1 px-1.5 ${vertical ? "flex-col py-1.5" : ""}`}
          data-drop={dragging && drag?.from === "card" ? "" : undefined}
        >
          {pinnedIcons.map((icon) => (
            <button
              key={icon.id}
              data-testid="tray-pinned-icon"
              data-tray-key={trayKey(icon)}
              className="lb-tray-cell lb-focus flex items-center justify-center border-none bg-transparent p-0"
              style={{ width: 28, height: 28, opacity: dragging === trayKey(icon) ? 0.35 : 1, touchAction: "none" }}
              aria-label={icon.name}
              onPointerEnter={(e) => showTip(e, icon)}
              onPointerLeave={() => setTip(null)}
              {...dragHandlers(icon, "bar")}
              onClick={(e) => {
                e.stopPropagation();
                if (suppressClick.current) return;
                setTip(null);
                run(icon, "open");
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                contextMenu(icon, e.currentTarget.getBoundingClientRect(), e.shiftKey);
              }}
            >
              <TrayGlyph icon={icon} size={16} />
            </button>
          ))}
          {pinnedIcons.length === 0 && <span className="lb-muted px-1 text-[11px]">Drop here</span>}
        </div>
      )}
      <Popover anchor={anchor} open={open} onClose={closeCardUnlessQuitting} width={CARD_WIDTH} testId="tray-card">
        <div data-testid="tray-panel" className="relative">
          <PanelHeader title={<span title="Right-click: the app's menu · Shift+right-click: Herzbar's options">Background apps</span>} value={<span className="lb-muted text-[12px] font-normal">{cardIcons.length}</span>} />
          {cardIcons.length > 0 ? (
            <div
              ref={gridRef}
              data-testid="tray-grid"
              className="lb-tray-grid grid justify-items-center border-t pt-1.5"
              style={{ gridTemplateColumns: `repeat(${COLUMNS}, ${TILE}px)`, gap: GAP, borderColor: "var(--lb-track)" }}
            >
              {cardIcons.map((icon) => (
                <button
                  key={icon.id}
                  data-testid="tray-icon"
                  data-self={icon.isSelf ? "" : undefined}
                  className="lb-tray-tile lb-focus flex items-center justify-center border-none bg-transparent p-0"
                  style={{ width: TILE, height: TILE, opacity: dragging === trayKey(icon) ? 0.35 : 1, touchAction: "none" }}
                  aria-label={icon.name}
                  onPointerEnter={(e) => showTip(e, icon)}
                  onPointerLeave={() => setTip(null)}
                  {...dragHandlers(icon, "card")}
                  onClick={(e) => {
                    e.stopPropagation();
                    if (suppressClick.current) return;
                    closeCard();
                    run(icon, "open");
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    contextMenu(icon, e.currentTarget.getBoundingClientRect(), e.shiftKey);
                  }}
                >
                  <TrayGlyph icon={icon} size={ICON} />
                </button>
              ))}
            </div>
          ) : (
            <div className="border-t py-3 text-center text-[12px] lb-muted" style={{ borderColor: "var(--lb-track)" }}>
              {!loaded ? t("tray.loading") : list.length > 0 ? "All icons are on the bar" : t("tray.none")}
            </div>
          )}
          {list.length > 0 && (
            <div className="mt-1.5 border-t px-1 pt-1.5 text-[11px] lb-faint" style={{ borderColor: "var(--lb-track)" }}>
              Drag an icon onto the bar to pin it
            </div>
          )}
        </div>
        {usb.drives && usb.drives.length > 0 && (
          <div data-testid="tray-usb" className="mt-1.5 border-t px-1 pt-1.5" style={{ borderColor: "var(--lb-track)" }}>
            <div className="mb-1 text-[10.5px] font-semibold uppercase tracking-wide lb-faint">{t("widget.usb.name")}</div>
            {usb.error && <div className="mb-1.5 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{usb.error}</div>}
            <UsbDriveRows drives={usb.drives} busy={usb.busy} onEject={usb.eject} />
          </div>
        )}
      </Popover>
      {tip &&
        tipIcon &&
        createPortal(
          <div ref={tipRef} data-testid="tray-tooltip" className="lb-tray-tip" data-below={tip.below ? "" : undefined} style={{ top: tip.y, whiteSpace: "pre" }}>
            {tipIcon.tip || tipIcon.name}
          </div>,
          document.body,
        )}
      {drag?.active &&
        createPortal(
          <div data-testid="tray-drag-ghost" className="pointer-events-none fixed z-[200]" style={{ left: drag.x - 12, top: drag.y - 12, filter: "drop-shadow(0 4px 10px rgba(0,0,0,.5))" }}>
            <TrayGlyph icon={drag.icon} size={24} />
          </div>,
          document.body,
        )}
      {menu && <TrayMenu menu={menu} pinned={pinnedSet.has(trayKey(menu.icon))} onTogglePin={togglePin} onAction={run} onClose={closeMenu} />}
    </div>
  );
}
