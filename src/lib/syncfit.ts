// syncfit (Richard, 2026-12-09): the backend watches syncfit's widget.json and pushes "syncfit:status" on change
// (no polling). One store for every window; the tile and the drop verb both read it.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";
import type { SyncfitSend, SyncfitStatus } from "../types/lucent";

let state: SyncfitStatus | null = null;
let started = false;
const listeners = new Set<() => void>();

function set(next: SyncfitStatus | null) {
  state = next;
  listeners.forEach((l) => l());
}

function start() {
  if (started || typeof window === "undefined") return;
  started = true;
  subscribe("syncfit:status", (s) => set(s));
  void ipc
    .syncfitStatus()
    .then((s) => state === null && set(s))
    .catch(() => undefined);
}

export function useSyncfit(): SyncfitStatus | null {
  start();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/** The daemon's heartbeat is fresh (its own staleAfterS, 270 s on AC, 510 s on battery). */
export function syncfitRunning(s: SyncfitStatus | null, nowMs: number): boolean {
  if (!s?.found || !s.supported || s.stopping || !s.heartbeatAt) return false;
  const at = Date.parse(s.heartbeatAt);
  return Number.isFinite(at) && nowMs - at <= s.staleAfterS * 1000;
}

/** A send's phase from syncfit's last-send.json: running, killed (exit still null after its deadline), or done. */
export function sendPhase(last: SyncfitSend | null | undefined, nowMs: number): "none" | "sending" | "unfinished" | "done" {
  if (!last) return "none";
  if (last.exit != null || last.finishedAt) return "done";
  const deadline = last.deadlineAt ? Date.parse(last.deadlineAt) : NaN;
  return Number.isFinite(deadline) && nowMs > deadline ? "unfinished" : "sending";
}

/** The last send left something behind: refused / cancelled / uncertain / skipped items, an error, nothing queued, or
 *  it never finished. A send still running is not a failure. */
export function sendFailed(s: SyncfitStatus | null, nowMs: number): boolean {
  const last = s?.lastSend;
  const phase = sendPhase(last, nowMs);
  if (phase === "unfinished") return true;
  if (phase !== "done" || !last) return false;
  return !!last.error || last.queued === 0 || (last.files != null && last.queued < last.files) || last.items.some((i) => i.state !== "queued");
}
