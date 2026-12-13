/**
 * One shared blink clock per window (perf, 2026-12-13: Richard's laptop idled at 25-50 % of a core, the WebView GPU
 * process the busiest). Every « pulse » on the dock (working Claude sessions, the mic dot, quota alerts, sync in
 * progress, Granola recording) used to be an endless CSS animation; even stepped, a running animation keeps Chromium
 * compositing the transparent always-on-top window at the display rate (120 Hz). Instead this flips
 * `<html data-blink>` every `BLINK_MS` and CSS dims the pulsing elements on "1": one frame per flip, and none at all
 * when nothing pulses. Paused while the window is hidden or slid away.
 */
export const BLINK_MS = 900;

let started = false;

export function startBlinkClock(): void {
  if (started || typeof document === "undefined") return;
  started = true;
  const root = document.documentElement;
  root.dataset.blink = "0";
  window.setInterval(() => {
    if (document.hidden || root.dataset.hidden === "true") {
      if (root.dataset.blink !== "0") root.dataset.blink = "0";
      return;
    }
    root.dataset.blink = root.dataset.blink === "1" ? "0" : "1";
  }, BLINK_MS);
}
