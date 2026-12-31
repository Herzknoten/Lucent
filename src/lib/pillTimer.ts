// The countdown started from the centre pill's panel. One per PC, seen by the pill on every screen: it lives in
// localStorage under the clock tile's prefix, so `readTimers` (the Now slot) lists it like any other.

import { useEffect, useSyncExternalStore } from "react";
import { formatTime } from "./format";
import { ipc } from "./ipc";

const KEY = "winglass.clock.timer.pill";
/** A timer that ended while the PC was off is dropped, not announced. */
const TOO_LATE = 60 * 60_000;

export interface PillTimer {
  kind: "countdown";
  minutes: number;
  endsAt: number;
}

const listeners = new Set<() => void>();
let raw: string | null | undefined;
let value: PillTimer | null = null;

function read(): PillTimer | null {
  let now: string | null = null;
  try {
    now = localStorage.getItem(KEY);
  } catch {
    /* no storage: no timer */
  }
  if (now === raw) return value;
  raw = now;
  try {
    const v = JSON.parse(now ?? "null") as PillTimer | null;
    value = v && v.kind === "countdown" && Number.isFinite(v.endsAt) && Number.isFinite(v.minutes) ? v : null;
  } catch {
    value = null;
  }
  return value;
}

const tell = () => listeners.forEach((l) => l());

function subscribe(l: () => void): () => void {
  if (listeners.size === 0) window.addEventListener("storage", tell); // another screen's bar
  listeners.add(l);
  return () => {
    listeners.delete(l);
    if (listeners.size === 0) window.removeEventListener("storage", tell);
  };
}

export const usePillTimer = (): PillTimer | null => useSyncExternalStore(subscribe, read);

export function setPillTimer(minutes: number | null): void {
  try {
    // Kept as « null », not removed: a window that opens puts missing keys back from the backend's older copy.
    if (minutes === null) localStorage.setItem(KEY, "null");
    else localStorage.setItem(KEY, JSON.stringify({ kind: "countdown", minutes, endsAt: Date.now() + minutes * 60_000 } satisfies PillTimer));
  } catch {
    /* no storage: no timer */
  }
  tell();
}

/** Announces the end. On the main bar only, in every bar style: the timer outlives a change of style. */
export function usePillTimerEnd(on: boolean): void {
  const timer = usePillTimer();
  useEffect(() => {
    if (!on || !timer) return;
    const left = timer.endsAt - Date.now();
    if (left < -TOO_LATE) return setPillTimer(null);
    const t = window.setTimeout(() => {
      setPillTimer(null);
      void ipc.pushToast({ id: `pill-timer-${Date.now()}`, kind: "system", title: `${timer.minutes} min timer finished`, subtitle: formatTime(new Date()) }).catch(() => undefined);
    }, Math.max(0, left));
    return () => window.clearTimeout(t);
  }, [on, timer]);
}
