// Long-running work in the Now slot (plan item, 2026-12-09; Richard chose Syncthing, 2026-12-13): folders syncing
// (pulling here, or uploading to another device) show as a progress ring with a percentage.

import { useEffect, useState } from "react";
import { ipc, subscribe } from "./ipc";
import type { SyncthingOverview } from "../types/lucent";

export interface SyncProgress {
  /** The folder's label, or "3 folders". */
  label: string;
  /** 0–100, the average over the syncing folders. */
  pct: number;
  count: number;
}

export function syncProgressOf(o: SyncthingOverview | null): SyncProgress | null {
  const syncing = (o?.folders ?? []).filter((f) => !f.paused && f.state === "syncing");
  if (syncing.length === 0) return null;
  const pct = syncing.reduce((sum, f) => sum + Math.max(0, Math.min(100, f.completion ?? 0)), 0) / syncing.length;
  return { label: syncing.length === 1 ? syncing[0].label || syncing[0].id : `${syncing.length} folders`, pct, count: syncing.length };
}

/**
 * One overview read at start (it also starts the backend's event stream and gives what is pulling now); after that
 * the backend pushes "syncthing:progress" from Syncthing's own events, uploads included. No polling.
 */
export function useSyncProgress(enabled = true): SyncProgress | null {
  const [progress, setProgress] = useState<SyncProgress | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    let pushed = false;
    const off = subscribe("syncthing:progress", (p) => {
      pushed = true;
      setProgress(p);
    });
    ipc
      .syncthingOverview()
      .then((o) => alive && !pushed && setProgress(syncProgressOf(o)))
      .catch(() => undefined);
    return () => {
      alive = false;
      off();
    };
  }, [enabled]);
  return progress;
}
