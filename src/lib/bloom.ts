// Light that spreads from the point of a press inside what was pressed (build 242). One listener for the page, one
// short-lived element per press, nothing at rest.

import { settleGlides } from "./glide";
import { motion, prefersReducedMotion } from "./motion";

const PRESSABLE = 'button, [role="button"], [role="menuitem"]';
/** Things that answer a press in their own way. */
const OWN_WAY = 'input, textarea, select, [role="switch"], [role="slider"], .lb-press-off, .lb-desktop-strip, .lb-winbtn-grip';

/** What lights up: the button, or the whole tile on the bar when that is what the press is about. */
export function pressed(target: Element): HTMLElement | null {
  if (target.closest(OWN_WAY)) return null;
  const button = target.closest<HTMLElement>(PRESSABLE);
  if (button?.matches(":disabled, [aria-disabled='true']")) return null;
  const tile = target.closest<HTMLElement>(".lb-pill .lb-card");
  // A small control inside a tile (play, next) lights up by itself.
  if (tile && (!button || button.contains(tile) || button.offsetWidth >= tile.clientWidth * 0.6)) return tile;
  return button;
}

function light(el: HTMLElement, x: number, y: number): void {
  const r = el.getBoundingClientRect();
  // Only what can be seen of it: a row half scrolled out of its list must not light up (or widen) what is around it.
  let [x1, y1, x2, y2] = [r.left, r.top, r.right, r.bottom];
  for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
    const { overflowX, overflowY } = getComputedStyle(p);
    if (overflowX === "visible" && overflowY === "visible") continue;
    const c = p.getBoundingClientRect();
    [x1, y1, x2, y2] = [Math.max(x1, c.left), Math.max(y1, c.top), Math.min(x2, c.right), Math.min(y2, c.bottom)];
  }
  if (x2 - x1 < 8 || y2 - y1 < 8) return;
  // Inside a card or menu the light belongs to it, so it scrolls, closes and leaves with it.
  const host = el.closest<HTMLElement>(".lb-pop, .lb-preview") ?? document.body;
  const spot = document.createElement("div");
  spot.className = "lb-bloom";
  spot.setAttribute("aria-hidden", "true");
  let [left, top] = [x1, y1];
  if (host !== document.body) {
    const h = host.getBoundingClientRect();
    spot.style.position = "absolute";
    left += host.scrollLeft - h.left - host.clientLeft;
    top += host.scrollTop - h.top - host.clientTop;
  }
  const look = getComputedStyle(el);
  Object.assign(spot.style, { left: `${left}px`, top: `${top}px`, width: `${x2 - x1}px`, height: `${y2 - y1}px`, borderRadius: look.borderRadius, color: look.color });
  const [px, py] = [x - r.left, y - r.top];
  // As far as the furthest corner.
  const reach = Math.hypot(Math.max(px, r.width - px), Math.max(py, r.height - py)) * 1.35;
  const glow = document.createElement("div");
  Object.assign(glow.style, { left: `${x - x1 - reach}px`, top: `${y - y1 - reach}px`, width: `${reach * 2}px`, height: `${reach * 2}px` });
  spot.append(glow);
  host.append(spot);
  const duration = motion().bloomMs;
  glow.animate([{ scale: 0.12 }, { scale: 1 }], { duration, easing: "cubic-bezier(0.2, 0.7, 0.3, 1)", fill: "both" });
  glow.animate([{ opacity: 0.6 }, { opacity: 1, offset: 0.15 }, { opacity: 0.7, offset: 0.45 }, { opacity: 0 }], { duration, fill: "both" });
  // A timer, not `finished`: whatever happens to the animation, the light goes.
  window.setTimeout(() => spot.remove(), duration + 20);
}

export function installBloom(): () => void {
  const onDown = (e: PointerEvent) => {
    settleGlides();
    if (e.button !== 0 || !(e.target instanceof Element) || prefersReducedMotion()) return;
    const el = pressed(e.target);
    if (el) light(el, e.clientX, e.clientY);
  };
  document.addEventListener("pointerdown", onDown, { capture: true, passive: true });
  return () => document.removeEventListener("pointerdown", onDown, { capture: true });
}
