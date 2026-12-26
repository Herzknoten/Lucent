// Things on the bar glide to a new place instead of jumping there, and come up from under the pointer when the bar
// returns (build 242). Only what is INSIDE a tile or an app button moves: the bar measures those boxes to centre itself
// and to fit the widgets, and the magnifier measures them too, so they are at their final place at once.

import { cursorPosition, getCurrentWindow } from "@tauri-apps/api/window";
import type { DockPosition } from "../types/lucent";
import { motion, prefersReducedMotion } from "./motion";
import { isRtl } from "./rtl";

/** A picture of the bar older than this belongs to a change that never came. */
const STALE_MS = 200;
const RISE = 20;

let before: { at: number; places: Map<Element, DOMRect>; isles: Map<Element, DOMRect> } | null = null;
/** On their way to a new place. */
let running: Animation[] = [];
/** New icons popping up: a second layout step right after must not cut them short. */
let pops: Animation[] = [];

const pill = () => document.querySelector<HTMLElement>(".lb-pill");

/** The boxes that keep their place in the layout; what moves is their children. */
function boxes(root: HTMLElement): HTMLElement[] {
  // Without a bar surface each tile has its own capsule, drawn on the box: it must not leave its content behind.
  // Nor may it leave the islands' acrylic, which Windows draws and cannot follow a glide.
  const still = root.classList.contains("lb-clear") || root.dataset.isles === "acrylic";
  const tiles = still ? "" : '[data-instance]:not([data-widget="apps"]), [data-island="start"], .lb-bell, .lb-isle-end, ';
  return [...root.querySelectorAll<HTMLElement>(`${tiles}[data-app-id]`)];
}

const inner = (box: HTMLElement) => [...box.children].filter((c): c is HTMLElement => c instanceof HTMLElement && !c.classList.contains("lb-isle-bg"));

/** The islands' own surfaces: they change width as well as place. */
const surfaces = (root: HTMLElement) => (root.dataset.isles && root.dataset.isles !== "acrylic" ? [...root.querySelectorAll<HTMLElement>(".lb-isle-bg")] : []);

/** Everything still on its way arrives now (a press must find things where they belong). */
export function settleGlides(): void {
  for (const a of [...running, ...pops]) a.cancel();
  running = [];
  pops = [];
}

/** Something is still on its way, so what is drawn is not where the layout has it. */
export const gliding = (): boolean => running.length > 0;

function glide(el: Element, frames: Keyframe[], options: KeyframeAnimationOptions): void {
  const a = el.animate(frames, { ...options, composite: "add" });
  running.push(a);
  a.onfinish = () => (running = running.filter((x) => x !== a));
}

function pop(icon: Element): void {
  const { bounce } = motion();
  const a = icon.animate([{ scale: 0.4, opacity: 0 }, { opacity: 1, offset: 0.4 }, { scale: 1, opacity: 1 }], { duration: bounce.ms, easing: bounce.easing });
  pops.push(a);
  a.onfinish = () => (pops = pops.filter((x) => x !== a));
}

/** How far something still is from its place. */
export function glideOffset(el: Element): [number, number] {
  if (running.length === 0 || !el.getAnimations().some((a) => running.includes(a))) return [0, 0];
  const [x = 0, y = 0] = getComputedStyle(el).translate.split(" ").map((v) => parseFloat(v) || 0);
  return [x, y];
}

/** Where something is once every glide is over (a card opened from a gliding tile belongs to the tile's place). */
export function restingRect(el: Element): DOMRect {
  const r = el.getBoundingClientRect();
  if (running.length === 0) return r;
  let [x, y] = [r.x, r.y];
  for (let n: Element | null = el; n && !n.classList.contains("lb-pill"); n = n.parentElement) {
    const [dx, dy] = glideOffset(n);
    x -= dx;
    y -= dy;
  }
  return new DOMRect(x, y, r.width, r.height);
}

/** Where a box is drawn: its place plus how far its content still is from it. */
function drawn(box: HTMLElement): DOMRect {
  const r = box.getBoundingClientRect();
  const [x, y] = box.firstElementChild ? glideOffset(box.firstElementChild) : [0, 0];
  return new DOMRect(r.x + x, r.y + y, r.width, r.height);
}

/** Call right before a change that moves tiles or icons. */
export function rememberPlaces(): void {
  const root = pill();
  if (before && performance.now() - before.at < STALE_MS) return;
  before = null;
  if (!root || document.hidden || document.documentElement.dataset.hidden === "true" || prefersReducedMotion()) return;
  before = { at: performance.now(), places: new Map(boxes(root).map((b) => [b, drawn(b)])), isles: new Map(surfaces(root).map((b) => [b, b.getBoundingClientRect()])) };
}

/** Call once that change is in the page (layout effect): whatever moved glides there, a new icon pops up. */
export function glideFromPlaces(): void {
  const root = pill();
  const was = before;
  before = null;
  if (!root || !was || performance.now() - was.at > STALE_MS) return;
  for (const a of running) a.cancel();
  running = [];
  const { follow } = motion();
  const strip = root.querySelector<HTMLElement>(".lb-strip");
  const s = strip?.getBoundingClientRect();
  const vertical = root.dataset.orient === "vertical";
  const now = boxes(root).map((box) => ({ box, to: box.getBoundingClientRect() }));
  const isles = surfaces(root).map((el) => ({ el, to: el.getBoundingClientRect() }));
  for (const { el, to } of isles) {
    const from = was.isles.get(el);
    if (!from || from.width === 0 || to.width === 0) continue;
    // Same limit as below, for its far end too.
    const rtl = isRtl();
    const room = !s || !strip?.contains(el) ? Infinity : rtl ? from.right - Math.min(s.left, to.left) : Math.max(s.right, to.right) - from.left;
    // From the start side: with a width and both insets set, the other one is ignored.
    const side = rtl ? "right" : "left";
    const off = rtl ? to.right - from.right : from.left - to.left;
    const width = Math.min(from.width, room);
    if (Math.abs(off) < 1 && Math.abs(width - to.width) < 1) continue;
    const a = el.animate([{ [side]: `${off}px`, width: `${width}px` }, { [side]: "0px", width: `${to.width}px` }], { duration: follow.ms, easing: follow.easing });
    running.push(a);
    a.onfinish = () => (running = running.filter((x) => x !== a));
  }
  for (const { box, to } of now) {
    if (to.width === 0) continue;
    const from = was.places.get(box);
    if (!from) {
      const icon = box.querySelector("[data-mag-icon]");
      if (icon) pop(icon);
      continue;
    }
    if (from.width === 0) continue;
    let dx = from.left - to.left;
    let dy = from.top - to.top;
    // Never drawn past the strip's scrolling end: that would count as a strip too narrow for its tiles.
    if (s && strip?.contains(box)) {
      if (vertical) dy = Math.min(dy, Math.max(0, s.bottom - to.bottom));
      else if (isRtl()) dx = Math.max(dx, Math.min(0, s.left - to.left));
      else dx = Math.min(dx, Math.max(0, s.right - to.right));
    }
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
    for (const el of inner(box)) glide(el, [{ translate: `${dx}px ${dy}px` }, { translate: "0px 0px" }], { duration: follow.ms, easing: follow.easing });
  }
}

/** The pointer along the bar in page px, or null when it is on another screen. */
async function pointerAlong(vertical: boolean): Promise<number | null> {
  try {
    const win = getCurrentWindow();
    const [p, o, s] = await Promise.all([cursorPosition(), win.innerPosition(), win.innerSize()]);
    const k = window.innerWidth > 0 ? s.width / window.innerWidth : devicePixelRatio;
    const [x, y] = [(p.x - o.x) / k, (p.y - o.y) / k];
    return x < 0 || y < 0 || x > window.innerWidth || y > window.innerHeight ? null : vertical ? y : x;
  } catch {
    return null;
  }
}

/** The bar comes back over the screen edge: its tiles follow in a wave that starts at the pointer. */
export async function emerge(position: DockPosition): Promise<void> {
  if (prefersReducedMotion() || document.hidden) return;
  const vertical = position === "left" || position === "right";
  const at = await pointerAlong(vertical);
  const root = pill();
  if (!root || document.documentElement.dataset.hidden === "true") return;
  settleGlides();
  const m = motion();
  const away = position === "bottom" || position === "right" ? RISE : -RISE;
  // An island rises whole, surface and contents.
  const whole = surfaces(root).length > 0;
  const items = (whole ? [...root.querySelectorAll<HTMLElement>("[data-island]")] : boxes(root)).map((box) => {
    const r = box.getBoundingClientRect();
    const middle = vertical ? r.top + r.height / 2 : r.left + r.width / 2;
    return { box, far: Math.abs(middle - (at ?? (vertical ? window.innerHeight : window.innerWidth) / 2)) };
  });
  for (const { box, far } of items) {
    const { easing, ms } = m.emerge(at === null ? 0 : Math.max(0, 1 - far / 400));
    for (const el of whole ? [...box.children] : inner(box)) {
      glide(el, [{ translate: vertical ? `${away}px 0px` : `0px ${away}px` }, { translate: "0px 0px" }], { duration: ms, delay: m.wave(far), easing, fill: "backwards" });
    }
  }
}
