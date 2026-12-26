// One look at Syncthing and the disk for the whole bar: the Health tile and the syncfit tile read the same answer, so
// they cannot contradict each other (Richard's one icon and one status for sync, 2026-12-22). Runs only while one of
// the two is on the bar.

import { useCallback, useEffect, useSyncExternalStore } from "react";
import { bus } from "../engine/EventBus";
import { away, confirmed, healthIssues, nextCheckMs, startingUp, trackNet, trackStalls, type HealthIssue, type NetState } from "./health";
import { errorMessage, ipc } from "./ipc";

export interface HealthView {
  issues: HealthIssue[];
  /** Something still starting; clears by itself. */
  starting: string | null;
  /** This PC has no internet. */
  offline: boolean;
  checkedAt: number | null;
  /** The syncfit tile is up and shows the sync trouble, so the Health tile leaves it out. */
  syncShownElsewhere: boolean;
}

const EMPTY: HealthView = { issues: [], starting: null, offline: false, checkedAt: null, syncShownElsewhere: false };
let view = EMPTY;
const listeners = new Set<() => void>();
let net: NetState | null = null;
let stalls: Record<string, { pct: number; since: number }> = {};
let seenErrors: Record<string, number> = {};
let logged: string | null = null;
let timer = 0;
let run = 0;
let badInARow = 0;
let looked = false;
let offBus: (() => void) | null = null;

function set(next: Partial<HealthView>) {
  view = { ...view, ...next };
  listeners.forEach((l) => l());
}

async function check(mine: number) {
  const nowMs = Date.now();
  let syncError: string | null = null;
  const [sync, disk] = await Promise.all([
    ipc.syncthingOverview().catch((e) => ((syncError = errorMessage(e)), null)),
    ipc.diskFree().catch(() => null),
  ]);
  // A slower, older look (Syncthing was hanging) must not write over a newer answer.
  if (mine !== run) return { bad: false, starting: false };
  net = trackNet(net, null, nowMs);
  // Time asleep or offline is no stall.
  stalls = away(net, nowMs) ? {} : trackStalls(stalls, sync, nowMs);
  const stalledSince = Object.fromEntries(Object.entries(stalls).map(([id, s]) => [id, s.since]));
  const all = confirmed(healthIssues({ sync, syncError, disk, stalledSince, nowMs, net }), seenErrors, nowMs);
  seenErrors = all.seen;
  const starting = startingUp({ sync, syncError, nowMs, net });
  set({ issues: all.issues, starting, offline: net?.online === false, checkedAt: nowMs });
  // One log line per change of state, kinds only.
  const kinds = [...all.issues.map((i) => i.id.split(":")[0]), ...(starting ? ["starting"] : [])];
  if (logged !== kinds.join()) {
    logged = kinds.join();
    void ipc.healthNote(kinds).catch(() => undefined);
  }
  // A folder error seen for the first time is looked at again shortly before it counts.
  return { bad: all.issues.length > 0 || all.pending, starting: starting !== null };
}

/** Look now, then again by itself. `asked`: a click, which does not make the next looks rarer. */
export async function lookNow(asked = true) {
  if (listeners.size === 0) return;
  // Before the first sample it is not known whether this PC is online: the first look is `start`'s.
  if (asked && !looked) return;
  looked = true;
  const mine = ++run;
  window.clearTimeout(timer);
  const { bad, starting } = await check(mine).catch(() => ({ bad: false, starting: false }));
  if (mine !== run || listeners.size === 0) return;
  badInARow = !bad ? 0 : asked ? Math.max(1, badInARow) : badInARow + 1;
  timer = window.setTimeout(() => void lookNow(false), nextCheckMs(bad, badInARow, starting));
}

function start() {
  // The first look waits for the first sample (a second or so), so a start without Wi-Fi shows no warning first.
  net = trackNet(net, bus.latest("telemetry:sample") ?? null, Date.now());
  if (net) void lookNow(false);
  else timer = window.setTimeout(() => void lookNow(false), 3000);
  // Online, offline or awake again: looked at right away, not up to five minutes later.
  offBus = bus.on("telemetry:sample", (sample) => {
    const before = net;
    net = trackNet(before, sample, Date.now());
    if (net?.since !== before?.since) void lookNow(false);
  });
}

/** `on` false (a picker preview): nothing is read. The caller also needs `useTelemetryDemand`. */
export function useHealth(on: boolean): HealthView {
  const subscribe = useCallback(
    (l: () => void) => {
      if (!on) return () => undefined;
      listeners.add(l);
      if (listeners.size === 1) start();
      return () => {
        listeners.delete(l);
        if (listeners.size > 0) return;
        run++;
        looked = false;
        window.clearTimeout(timer);
        offBus?.();
        offBus = null;
      };
    },
    [on],
  );
  const now = useSyncExternalStore(subscribe, () => view);
  return on ? now : EMPTY;
}

/** The syncfit tile says it is showing the sync trouble itself. */
export function useShowsSync(shows: boolean) {
  useEffect(() => {
    if (!shows) return;
    set({ syncShownElsewhere: true });
    return () => set({ syncShownElsewhere: false });
  }, [shows]);
}
