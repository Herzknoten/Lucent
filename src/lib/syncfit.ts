// syncfit (Richard, 2026-12-09): the backend watches syncfit's widget.json and pushes "syncfit:status" on change
// (no polling). One store for every window; the tile and the drop verb both read it.

import { useEffect, useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";
import { plainReason } from "./syncfitWords";
import type { SyncfitConflict, SyncfitSend, SyncfitStatus } from "../types/lucent";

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

// The syncfit tile is on this bar (and shows its warnings).
let tiles = 0;
const tileListeners = new Set<() => void>();

export function useIsSyncfitTile(on: boolean) {
  useEffect(() => {
    if (!on) return;
    const change = (by: number) => {
      tiles += by;
      tileListeners.forEach((l) => l());
    };
    change(1);
    return () => change(-1);
  }, [on]);
}

export function useSyncfitTile(): boolean {
  return useSyncExternalStore(
    (l) => {
      tileListeners.add(l);
      return () => tileListeners.delete(l);
    },
    () => tiles > 0,
  );
}

/** The daemon's heartbeat is fresh (its own staleAfterS, 270 s on AC, 510 s on battery). */
export function syncfitRunning(s: SyncfitStatus | null, nowMs: number): boolean {
  if (!s?.found || !s.supported || s.stopping || !s.heartbeatAt) return false;
  const at = Date.parse(s.heartbeatAt);
  return Number.isFinite(at) && nowMs - at <= s.staleAfterS * 1000;
}

/** A send's phase from syncfit's last-send.json: running, ended without a result (its process is gone), or done. */
export function sendPhase(last: SyncfitSend | null | undefined, nowMs: number): "none" | "sending" | "unfinished" | "done" {
  if (!last) return "none";
  if (last.exit != null || last.finishedAt) return "done";
  const deadline = last.deadlineAt ? Date.parse(last.deadlineAt) : NaN;
  return !last.alive && Number.isFinite(deadline) && nowMs > deadline ? "unfinished" : "sending";
}

export interface SendTrouble {
  /** « unsure »: it may have arrived (stopped halfway, or no result), so never « not sent ». */
  kind: "failed" | "unsure";
  title: string;
  /** One file: its name goes in the popup's title. */
  name: string | null;
  /** Said once under the list, or instead of one. */
  note: string | null;
  items: { path: string; name: string; why: string; raw: string }[];
  more: number;
  /** When it ended. */
  at: string | null;
}

const CHECK = 'it may have been sent; check "To rec-dev" before you send it again';

/** Pure: what the last send left behind, by the same rules as syncfit's own icon (SendStatus.Read); null: nothing. */
export function sendTrouble(send: SyncfitSend | null | undefined, nowMs: number): SendTrouble | null {
  const phase = sendPhase(send, nowMs);
  if (!send || phase === "none" || phase === "sending") return null;
  if (phase === "unfinished") return { kind: "unsure", title: "The last send left no result", name: null, note: CHECK, items: [], more: 0, at: send.deadlineAt };
  if (send.exit === 0) return null;
  const left = send.items.filter((i) => i.state !== "queued" && i.state !== "cancelled");
  const items = left.map((i) => ({
    path: i.path,
    name: i.path.split(/[\\/]/).pop() || "(unnamed item)",
    why: i.state === "uncertain" ? CHECK : i.state === "skipped" ? "not tried, because the send stopped earlier" : plainReason(i.reason),
    raw: i.reason ?? i.state,
  }));
  const files = send.files ?? send.items.length;
  // A long record leaves items out, sent ones too; « queued » counts every sent one.
  const total = send.itemsOmitted > 0 ? Math.max(items.length, files - send.queued) : items.length;
  if (total === 0) {
    if (!send.error || send.items.length > 0) return null;
    return { kind: "failed", title: "The last send did not start", name: null, note: plainReason(send.error), items: [], more: 0, at: send.finishedAt };
  }
  let unsure = left.filter((i) => i.state === "uncertain").length;
  // The one being copied when time ran out can be among those left out.
  const hidden = send.exit === 4 && send.itemsOmitted > 0 && unsure === 0 && total > items.length;
  if (hidden) unsure = 1;
  const stopped = (left.some((i) => i.state === "skipped") || send.itemsOmitted > 0) && send.error ? `The send stopped: ${plainReason(send.error)}` : null;
  const of = Math.max(total, files);
  const count = `${total}${of > total ? ` of ${of}` : ""} file${of === 1 ? "" : "s"}`;
  return {
    kind: unsure === total ? "unsure" : "failed",
    title: unsure === total ? `Check ${count}` : unsure > 0 ? `${count} not sent or not certain` : `${count} not sent`,
    name: total === 1 && items.length === 1 ? items[0].name : null,
    note: hidden ? `One of them: ${CHECK}` : stopped,
    items,
    more: total - items.length,
    at: send.finishedAt,
  };
}

/** Unconfirmed files this old read « Not confirmed yet » (amber) instead of « Sent, confirming… » (Richard,
 *  2026-12-10: « queued » read as stuck behind another file; the files are syncing, only rec-dev's receipt is due). */
export const CONFIRM_LATE_MS = 15 * 60_000;

/** The time of day of an ISO stamp, « 3:42 PM ». */
export function clockOf(iso: string | null | undefined): string {
  const at = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(at) ? new Date(at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : "";
}

export const conflictKey = (c: SyncfitConflict) => `${c.folder}|${c.path}`;

/** Pure: a conflict copy's own file and when it was made: « deck.sync-conflict-20261212-101500-ABCDEFG.pptx » is deck.pptx. */
export function conflictName(path: string): { name: string; day: string } {
  const file = path.split(/[\\/]/).pop() || path;
  const m = /^(.*)\.sync-conflict-(\d{4})(\d\d)(\d\d)-\d{6}(?:-[A-Z0-9]+)?(\..*)?$/.exec(file);
  if (!m) return { name: file, day: "" };
  const made = new Date(Number(m[2]), Number(m[3]) - 1, Number(m[4]));
  return { name: m[1] + (m[5] ?? ""), day: made.toLocaleDateString([], { month: "short", day: "numeric" }) };
}
