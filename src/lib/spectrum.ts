// The live spectrum of what is playing (backend win32/audio_viz.rs), for the music visualizers (Richard, 2026-12-12:
// « more audio related visualizatiosn to make it mroe lively »). Levels live in a plain buffer read by canvas
// animation frames, never in React state (they change 30 times a second). While any visualizer in this window is
// shown, a heartbeat every 4 s keeps the backend's capture going; it stops 12 s after the last one.

import { useEffect } from "react";
import { ipc, subscribe } from "./ipc";

export const BANDS = 16;
const levels = new Float32Array(BANDS);
let bass = 0;
let users = 0;
let beat: number | undefined;
let off: (() => void) | null = null;
const listeners = new Set<() => void>();

/** The latest levels (0..1, low to high) and bass energy (0..1). */
export function spectrumNow(): { levels: Float32Array; bass: number } {
  return { levels, bass };
}

/** Called when new levels came in: a settled visualizer draws again. */
export function onSpectrum(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function start() {
  off = subscribe("audio:spectrum", (s) => {
    for (let i = 0; i < BANDS; i++) levels[i] = (s.b[i] ?? 0) / 255;
    bass = s.bass / 255;
    listeners.forEach((l) => l());
  });
  const ping = () => void ipc.audioVizSubscribe(true).catch(() => undefined);
  ping();
  beat = window.setInterval(ping, 4000);
}

function stop() {
  off?.();
  off = null;
  window.clearInterval(beat);
  void ipc.audioVizSubscribe(false).catch(() => undefined);
  levels.fill(0);
  bass = 0;
}

/** Keeps the spectrum coming while `on` (one per visualizer; any number may be on at once). */
export function useSpectrumFeed(on: boolean) {
  useEffect(() => {
    if (!on) return;
    if (users++ === 0) start();
    return () => {
      if (--users === 0) stop();
    };
  }, [on]);
}

/** Whether visualizers should run: the setting, something playing, and not « Mode économie » or reduced motion. */
export function visualizerAllowed(settingOn: boolean | undefined, playing: boolean): boolean {
  if (settingOn === false || !playing) return false;
  if (typeof document !== "undefined" && document.documentElement.dataset.eco === "true") return false;
  if (typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return false;
  return true;
}
