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

// Plain words (Richard, 2026-12-10: « queued », « request stall restart » meant nothing to him). syncfit's reason and
// error fields are internal tokens; the tile maps them and keeps the raw token for the tooltip only.
export function plainReason(token: string | null | undefined): string {
  const t = (token ?? "").toLowerCase();
  if (t.includes("busy")) return "another send was running, try again";
  if (t.includes("timeout")) return "timed out, check rec-dev before sending again";
  if (t.includes("no-selection") || t.includes("no selection")) return "nothing was selected";
  return "could not send";
}

/** « Sent to rec-dev: 3 files », « Delivered: 3 files », « Not sent: 1 of 3 (another send was running, try again) ». */
export function sendSummary(last: SyncfitSend, lastReceiptAt: string | null): string {
  const files = last.files ?? last.items.length;
  const sent = last.queued;
  const notSent = Math.max(0, files - sent);
  const firstReason = last.items.find((i) => i.state !== "queued")?.reason ?? last.error;
  const plural = (n: number) => `${n} file${n === 1 ? "" : "s"}`;
  if (sent === 0) return `Not sent${files ? `: ${plural(files)}` : ""} (${plainReason(firstReason)})`;
  if (notSent > 0) return `Not sent: ${notSent} of ${files} (${plainReason(firstReason)})`;
  const delivered = !!lastReceiptAt && !!last.finishedAt && Date.parse(lastReceiptAt) >= Date.parse(last.finishedAt);
  return `${delivered ? "Delivered" : "Sent to rec-dev"}: ${plural(sent)}`;
}
