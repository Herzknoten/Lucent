// Interactive-region bookkeeping for click-through overlay windows (dock + toast).
// Every registered element's bounding box (physical px) is sent to the backend, which toggles
// set_ignore_cursor_events as the cursor enters/leaves them. "Capture" mode makes the entire
// window interactive (drags, open context menus). "Hold" tells the auto-hide engine to keep the dock
// shown: a flyout / preview / menu is open or a text field has focus.

import { useEffect, type RefObject } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ipc, subscribe, type HitRect } from "./ipc";

const elements = new Set<HTMLElement>();
const holdElements = new Set<HTMLElement>();
let captureCount = 0;
let lastSent = "";
let frame = 0;
let started = false;

/** The backend adds this many physical px around every rect (HIT_PAD in window_manager.rs). */
const HIT_PAD = 8;
/** What stays of it at an island's ends: what lies between two islands belongs to the windows below. */
const ISLE_PAD = 2;

function flush(): void {
  frame = 0;
  const narrower = (HIT_PAD - ISLE_PAD) / (window.devicePixelRatio || 1);
  // CSS px: the backend maps them with the window's real client width, so a stale or zoomed
  // devicePixelRatio (dock moved to a screen with another scale) can no longer shift the right side.
  const rects: HitRect[] = [];
  for (const el of elements) {
    if (!el.isConnected) continue;
    // A card that grows out of its tile is clickable at its full size from the start (fixed to the window, so its
    // layout box is in page px).
    const r = el.matches(".lb-pop[data-liquid]") ? new DOMRect(el.offsetLeft, el.offsetTop, el.offsetWidth, el.offsetHeight) : el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    if (el.matches("[data-island], .lb-isle-foot")) rects.push([r.left + narrower, r.top, Math.max(1, r.width - 2 * narrower), r.height]);
    else rects.push([r.left, r.top, r.width, r.height]);
  }
  const capture = captureCount > 0;
  const active = document.activeElement;
  // Only fields you type in hold the dock: a file / checkbox / colour input keeps focus after use (the image
  // frame's file picker did) and would keep an auto-hiding dock shown forever.
  const textInput = active instanceof HTMLInputElement && !["file", "checkbox", "radio", "button", "submit", "range", "color"].includes(active.type);
  const typing = document.hasFocus() && (textInput || active instanceof HTMLTextAreaElement);
  const hold = capture || typing || [...holdElements].some((el) => el.isConnected);
  const cssWidth = window.innerWidth;
  const key = JSON.stringify([rects, capture, hold, cssWidth]);
  if (key === lastSent) return;
  lastSent = key;
  void ipc.setHitRegions(rects, capture, hold, cssWidth).catch(() => {
    lastSent = "";
  });
}

export function scheduleHitFlush(): void {
  if (!frame) frame = requestAnimationFrame(flush);
}

function ensureStarted(): void {
  if (started) return;
  started = true;
  // Catch CSS transitions / layout shifts that no observer reports.
  // Not while the dock is slid away (DataHub sets data-hidden): nothing is interactive then.
  // Perf (2026-12-13): every 250 ms measured every hit element in every dock (a layout per tick, all day). Transitions and
  // animations now report themselves; the timer is only a slow safety net.
  window.setInterval(() => document.documentElement.dataset.hidden !== "true" && !document.hidden && scheduleHitFlush(), 1500);
  for (const ev of ["transitionend", "transitioncancel", "animationend", "pointerup", "pointerleave"]) document.addEventListener(ev, scheduleHitFlush, true);
  document.addEventListener("transitionrun", () => window.setTimeout(scheduleHitFlush, 120), true);
  window.addEventListener("resize", scheduleHitFlush);
  window.addEventListener("focusin", scheduleHitFlush);
  window.addEventListener("focusout", scheduleHitFlush);
  window.addEventListener("blur", scheduleHitFlush);
  // Backend watchdog (window_manager `StaleHold`): a hold outlived the pointer, the buttons and focus. A synthetic
  // blur closes everything that listens for it: popovers, menus, the tray overflow, previews, magnification, drags.
  const label = getCurrentWindow().label;
  subscribe("dock:release-holds", (target) => {
    if (target === label) window.dispatchEvent(new Event("blur"));
  });
}

/** `hold`: while registered, the element keeps an auto-hiding dock shown (flyouts, previews). */
export function registerHitElement(el: HTMLElement, hold = false): () => void {
  ensureStarted();
  elements.add(el);
  if (hold) holdElements.add(el);
  const ro = new ResizeObserver(scheduleHitFlush);
  ro.observe(el);
  scheduleHitFlush();
  return () => {
    ro.disconnect();
    elements.delete(el);
    holdElements.delete(el);
    scheduleHitFlush();
  };
}

/** Make the whole window interactive until the returned release function is called. */
export function pushCapture(): () => void {
  ensureStarted();
  captureCount += 1;
  scheduleHitFlush();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    captureCount = Math.max(0, captureCount - 1);
    scheduleHitFlush();
  };
}

/**
 * `pushCapture` for a pointer drag: `end` also runs on a window-level pointerup / pointercancel / blur, so a drag
 * whose element lost its pointer capture or unmounted still ends. Otherwise the whole dock window stayed
 * interactive (clicks on the desktop under it lost) and auto-hide stayed held. `end` must be idempotent.
 */
export function pushDragCapture(end: (e: Event) => void): () => void {
  const release = pushCapture();
  // A move with no button down means the release was lost: cancel (not a drop) instead of keeping the whole window
  // eating clicks (#35, half the screen dead until the dock lost focus).
  const move = (e: PointerEvent) => {
    if ((e.buttons & 1) === 0) end(new Event("pointercancel"));
  };
  window.addEventListener("pointerup", end);
  window.addEventListener("pointercancel", end);
  window.addEventListener("blur", end);
  window.addEventListener("pointermove", move);
  return () => {
    window.removeEventListener("pointerup", end);
    window.removeEventListener("pointercancel", end);
    window.removeEventListener("blur", end);
    window.removeEventListener("pointermove", move);
    release();
  };
}

export function useHitRegion(ref: RefObject<HTMLElement | null>, enabled = true, hold = false): void {
  useEffect(() => {
    const el = ref.current;
    if (!el || !enabled) return;
    return registerHitElement(el, hold);
  }, [ref, enabled, hold]);
}

export function useCapture(active: boolean): void {
  useEffect(() => {
    if (!active) return;
    return pushCapture();
  }, [active]);
}
