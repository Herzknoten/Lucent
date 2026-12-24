/**
 * One shared blink clock per window (perf, 2026-12-13: Richard's laptop idled at 25-50 % of a core, the WebView GPU
 * process the busiest). Every « pulse » on the dock (working Claude sessions, the mic dot, quota alerts, sync in
 * progress, Granola recording) used to be an endless CSS animation; even stepped, a running animation keeps Chromium
 * compositing the transparent always-on-top window at the display rate (120 Hz). Instead this flips
 * `<html data-blink>` every `BLINK_MS` and CSS dims the pulsing elements on "1": one frame per flip, and none at all
 * when nothing pulses. Paused while the window is hidden or slid away.
 */
export const BLINK_MS = 900;
/** Everything index.css dims on `html[data-blink="1"]`; keep in step with it. */
const PULSING = '.lb-mic-dot, .lb-card[data-alert="critical"], .lb-stack-pulse, .lb-now-rec, .lb-session-dot[data-state="working"]';

let started = false;

export function startBlinkClock(): void {
  if (started || typeof document === "undefined") return;
  started = true;
  const root = document.documentElement;
  root.dataset.blink = "0";
  const tick = () => {
    if (document.hidden) {
      if (root.dataset.blink !== "0") root.dataset.blink = "0";
      return;
    }
    // Perf (build 112): nothing pulsing on screen, no flip, so no style pass and no frame every 0.9 s all day.
    if (!document.querySelector(PULSING)) {
      if (root.dataset.blink !== "0") root.dataset.blink = "0";
      return;
    }
    root.dataset.blink = root.dataset.blink === "1" ? "0" : "1";
  };
  // Slid away, or the PC locked or dark (DataHub sets data-hidden) the clock stops, instead of waking the page every 0.9 s for nothing.
  let timer: number | undefined;
  const follow = () => {
    window.clearInterval(timer);
    timer = undefined;
    if (root.dataset.hidden === "true") root.dataset.blink = "0";
    else timer = window.setInterval(tick, BLINK_MS);
  };
  new MutationObserver(follow).observe(root, { attributes: true, attributeFilter: ["data-hidden"] });
  follow();
}
