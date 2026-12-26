// Motion for flyouts (build 222): pages that slide, cards that change height smoothly. Web Animations API: no React
// render per frame, and nothing runs unless something just changed.

import { createElement, useEffect, useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { makeMotion, type Motion, type MotionSpeed, type MotionStyle } from "./spring";

/** Windows 11's decelerating curve: gone fast, settles softly. */
export const OUT = "cubic-bezier(0, 0, 0, 1)";
const PAGE_MS = 260;
/** Fades run evenly: on the decelerating curve they are over within two frames, which reads as a pop. */
export const FADE_MS = 110;
const GROW_MS = 260;
const SHRINK_MS = 200;
/** Smaller height changes than this simply happen. */
const MIN_CHANGE = 4;

let current: Motion = makeMotion("springy", "normal");

/** The springs this window moves on (Settings › Bar movement). */
export const motion = (): Motion => current;

/** Takes the setting over, for the stylesheet too (`--lb-bounce`, `--lb-follow`, `--lb-hop-ms`). */
export function applyMotion(style: MotionStyle = "springy", speed: MotionSpeed = "normal"): void {
  current = makeMotion(style, speed);
  const root = document.documentElement;
  root.dataset.motion = style;
  for (const name of ["bounce", "follow"] as const) {
    root.style.setProperty(`--lb-${name}`, current[name].easing);
    root.style.setProperty(`--lb-${name}-ms`, `${current[name].ms}ms`);
  }
  root.style.setProperty("--lb-hop-ms", `${current.hopMs}ms`);
}

export function prefersReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * The page inside a flyout. When `id` changes the new page slides in: from the end going into a page, from the start
 * going back to `root`. The first page does not move (the card itself is opening).
 */
export function FlyoutPage({ id, root = "main", children }: { id: string; root?: string; children: ReactNode }) {
  const ref = useRef<HTMLDivElement | null>(null);
  const shown = useRef(id);
  useLayoutEffect(() => {
    if (shown.current === id) return;
    shown.current = id;
    if (prefersReducedMotion()) return;
    const from = (id === root ? -28 : 28) * (document.documentElement.dir === "rtl" ? -1 : 1);
    ref.current?.animate([{ translate: `${from}px 0` }, { translate: "0 0" }], { duration: PAGE_MS, easing: OUT });
    ref.current?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: FADE_MS });
  }, [id, root]);
  return createElement("div", { ref }, children);
}

/**
 * While `active`, a card whose content changes height glides to it instead of jumping (another page, a list that
 * arrives, a notice). The layout is final at once; only the drawn height runs behind.
 */
export function useSmoothHeight(card: RefObject<HTMLElement | null>, active: boolean): void {
  useEffect(() => {
    const el = card.current;
    if (!el || !active || prefersReducedMotion()) return;
    let height = el.offsetHeight;
    let running: { anim: Animation; timer: number; overflow: string } | null = null;
    const stop = () => {
      if (!running) return;
      const { anim, timer, overflow } = running;
      running = null;
      window.clearTimeout(timer);
      anim.cancel();
      el.style.overflowY = overflow;
    };
    const go = () => {
      const from = height;
      height = el.offsetHeight;
      if (Math.abs(height - from) < MIN_CHANGE) return;
      const duration = height > from ? GROW_MS : SHRINK_MS;
      const overflow = el.style.overflowY;
      const anim = el.animate([{ height: `${from}px` }, { height: `${height}px` }], { duration, easing: OUT });
      // No scroll bar flashing by while the card is shorter than its content.
      el.style.overflowY = "hidden";
      // A timer, not `finished`: a paused or replaced animation must never leave the card at a wrong height. What
      // changed meanwhile is caught up with afterwards.
      const timer = window.setTimeout(() => {
        stop();
        go();
      }, duration + 20);
      running = { anim, timer, overflow };
    };
    const seen = new ResizeObserver(() => {
      if (!running) go();
    });
    seen.observe(el, { box: "border-box" });
    return () => {
      seen.disconnect();
      stop();
    };
  }, [card, active]);
}
