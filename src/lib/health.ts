// The health tile (build 132; Richard picked it 2026-12-13): quiet while everything works, amber only when something
// is wrong. Pure checks here; the tile polls every 5 minutes (one local Syncthing read and one disk read, no network).

import type { SyncthingOverview, TelemetrySample } from "../types/lucent";

export interface HealthIssue {
  id: string;
  title: string;
  detail: string;
}

export interface HealthInput {
  /** Syncthing's overview, null when the read failed; `syncError` says why. */
  sync: SyncthingOverview | null;
  syncError: string | null;
  disk: { freeGb: number; totalGb: number } | null;
  /** Folder id -> since when (ms) it has been syncing without its completion moving. */
  stalledSince: Record<string, number>;
  nowMs: number;
  /** This PC's own connection (`trackNet`); absent: not known, taken as online. */
  net?: NetState | null;
}

/** Is this PC online, since when (ms, 0: since before we looked), and when that was last seen. */
export interface NetState {
  online: boolean;
  since: number;
  seen: number;
}

/** No sample for this long: the PC slept, and its connections start over. */
const SLEPT_MS = 30_000;

/** Pure: carry the PC's connection from one telemetry sample to the next (`sample` null: only time has passed). */
export function trackNet(prev: NetState | null, sample: Pick<TelemetrySample, "networkType" | "netBlocked"> | null, nowMs: number): NetState | null {
  if (!sample && !prev) return null;
  const online = sample ? sample.networkType !== "disconnected" && !(sample.networkType === "wifi" && sample.netBlocked) : prev!.online;
  if (!prev) return { online, since: 0, seen: nowMs };
  const restarted = online !== prev.online || nowMs - prev.seen > SLEPT_MS;
  return { online, since: restarted ? nowMs : prev.since, seen: sample || restarted ? nowMs : prev.seen };
}

/** Pure: no device can be expected to be connected: this PC is offline, or came online (or woke) moments ago. */
export function away(net: NetState | null | undefined, nowMs: number): boolean {
  return !!net && (!net.online || nowMs - net.since < CONNECT_S * 1000);
}

// What the backend says when Syncthing does not answer (win32/syncthing.rs).
export const NOT_RUNNING = "Syncthing isn't running";
export const STARTING = "Syncthing is starting";
const NOT_ANSWERING = "Syncthing is running but not answering";

export const LOW_DISK_GB = 10;
/** After a start its devices connect within a few minutes (4 at most on 2026-12-22): until then offline is normal. */
export const CONNECT_S = 5 * 60;
export const STALL_MS = 30 * 60_000;

/** Pure: something still starting, which clears by itself and is no issue; null when nothing is. */
export function startingUp(input: Pick<HealthInput, "sync" | "syncError" | "net" | "nowMs">): string | null {
  if (!input.sync) return input.syncError === STARTING ? STARTING : null;
  const { devices, uptimeS } = input.sync;
  // Offline there is nothing to wait for: that is fine as it is (« okay when not connecting is due to wifi »).
  if (input.net && !input.net.online) return null;
  const young = (uptimeS != null && uptimeS < CONNECT_S) || away(input.net, input.nowMs);
  return devices.length > 0 && devices.every((d) => !d.connected) && young ? "Sync devices are connecting" : null;
}

/** Pure: what is wrong right now, most important first. Empty: all good. */
export function healthIssues(input: HealthInput): HealthIssue[] {
  const out: HealthIssue[] = [];
  const starting = startingUp(input);
  const cutOff = away(input.net, input.nowMs);
  if (input.disk && input.disk.totalGb > 0 && input.disk.freeGb < LOW_DISK_GB) {
    out.push({ id: "disk", title: "Low disk space", detail: `${input.disk.freeGb.toFixed(1)} GB free on the system drive` });
  }
  // Syncthing never set up on this PC is not a problem; anything else that stops the read is.
  if (!input.sync && !starting && input.syncError && !/not (configured|installed|set up)|no api key|not found/i.test(input.syncError)) {
    out.push({ id: "syncthing", title: input.syncError === NOT_RUNNING ? NOT_RUNNING : "Syncthing is not answering", detail: input.syncError === NOT_RUNNING ? "Nothing syncs until it runs again" : input.syncError === NOT_ANSWERING ? "It is running, but does not respond" : input.syncError.slice(0, 120) });
  }
  if (input.sync) {
    const devices = input.sync.devices;
    if (!starting && !cutOff && devices.length > 0 && devices.every((d) => !d.connected)) {
      out.push({ id: "devices", title: "No sync device connected", detail: devices.map((d) => d.name || d.id.slice(0, 7)).slice(0, 3).join(", ") + " offline" });
    }
    for (const f of input.sync.folders) {
      if (f.paused) continue;
      const name = f.label || f.id;
      if ((f.errors > 0 || f.state === "error") && !onlyOpenElsewhere(f) && !(cutOff && lostPeers(f))) out.push({ id: `folder-error:${f.id}`, title: `Sync errors in ${name}`, detail: f.errors > 0 ? `${f.errors} item${f.errors === 1 ? "" : "s"} could not sync` : "The folder stopped with an error" });
      const since = input.stalledSince[f.id];
      if (!cutOff && since !== undefined && input.nowMs - since >= STALL_MS) {
        out.push({ id: `folder-stuck:${f.id}`, title: `${name} looks stuck`, detail: `Syncing at ${Math.round(f.completion ?? 0)}% with no progress for ${Math.round((input.nowMs - since) / 60_000)} min` });
      }
    }
  }
  return out;
}

/** Syncthing's own words for a file it could not fetch because the device that has it went offline. */
function lostPeers(f: { state: string; errorText: string | null }): boolean {
  return f.state !== "error" && /no connected device has|peers who had this file went away/i.test(f.errorText ?? "");
}

/** Pure: carry the « syncing without progress since » marks from one poll to the next. */
export function trackStalls(prev: Record<string, { pct: number; since: number }>, sync: SyncthingOverview | null, nowMs: number): Record<string, { pct: number; since: number }> {
  const next: Record<string, { pct: number; since: number }> = {};
  for (const f of sync?.folders ?? []) {
    if (f.paused || f.state !== "syncing") continue;
    const pct = f.completion ?? 0;
    const before = prev[f.id];
    next[f.id] = before && Math.abs(before.pct - pct) < 0.05 ? before : { pct, since: nowMs };
  }
  return next;
}

/**
 * When the tile looks again. All well: every five minutes. Something wrong: soon, then less and less often (15 s,
 * 30 s, 1 min, ... up to five minutes), so a trouble that clears by itself, like Syncthing still starting when
 * Herzbar does, leaves the tile without a click (build 198; Richard, 2026-12-20: after a start it only showed
 * healthy once he clicked it).
 */
/**
 * A folder whose one error is a file that another app holds open (a document open in Word): it syncs when he closes
 * it, so it is no health item (build 208; on 2026-12-20 the tile went amber and back every few minutes while a pitch
 * was open in Word). Only the first error's text is known, so two or more errors still count.
 */
export function onlyOpenElsewhere(f: { errors: number; state: string; errorText: string | null; errorsOpenElsewhere?: boolean }): boolean {
  if (f.state === "error" || f.errors < 1) return false;
  // The backend read the whole list (build 210); before that only the first error's text was known.
  return f.errorsOpenElsewhere ?? (f.errors === 1 && /being used by another process/i.test(f.errorText ?? ""));
}

/**
 * Pure. Folder errors count once they were there on two looks in a row: Syncthing reports a count a moment before
 * its error list is readable, and a file busy for one scan is gone on the next (the tile still flipped once on
 * 2026-12-20 with a document open in Word). Two looks can start together (a reconnect, an opened flyout), so the two
 * are at least CONFIRM_MS apart. `before`: when each folder error of the last look was first seen.
 */
export const CONFIRM_MS = 10_000;
export function confirmed(found: HealthIssue[], before: Record<string, number>, nowMs: number): { issues: HealthIssue[]; seen: Record<string, number>; pending: boolean } {
  const seen: Record<string, number> = {};
  for (const i of found) if (i.id.startsWith("folder-error:")) seen[i.id] = before[i.id] ?? nowMs;
  const fresh = (i: HealthIssue) => i.id in seen && nowMs - seen[i.id] < CONFIRM_MS;
  return { issues: found.filter((i) => !fresh(i)), seen, pending: found.some(fresh) };
}

export function nextCheckMs(bad: boolean, badInARow: number, starting = false): number {
  // Still starting: a steady look, so the tile is right within seconds of it being up (it was 4 min late on 2026-12-22).
  if (starting) return 15_000;
  const steady = 5 * 60_000;
  return bad ? Math.min(steady, 15_000 * 2 ** Math.max(0, badInARow - 1)) : steady;
}

export interface SyncHeadline {
  id: string;
  title: string;
  detail: string;
  /** Wrong (amber), or something that passes by itself (grey). */
  warn: boolean;
  /** Nothing can go out while this lasts; false: one folder's own trouble. */
  blocks: boolean;
}

/** Pure: Syncthing's state for the syncfit tile, the only place that shows it (Richard, 2026-12-22); null: all fine. */
export function syncHeadline(h: { issues: HealthIssue[]; starting: string | null; offline: boolean }): SyncHeadline | null {
  const sync = h.issues.filter((i) => i.id !== "disk");
  const first = sync[0];
  if (first) {
    const more = sync.length - 1;
    return { id: first.id, title: first.title, detail: first.detail + (more ? ` · and ${more} more` : ""), warn: true, blocks: !first.id.startsWith("folder-") };
  }
  if (h.offline) return { id: "offline", title: "No internet", detail: "Sync goes on once you are connected", warn: false, blocks: true };
  if (h.starting) return { id: "starting", title: h.starting, detail: "Nothing to do", warn: false, blocks: true };
  return null;
}
