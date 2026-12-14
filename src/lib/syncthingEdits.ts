// Office documents whose edits Herzbar pushes through Syncthing (« Sync my edits », win32/syncthing.rs), for the syncfit
// tile's badge. Read once and again on each "syncthing:changed" (the watcher emits it whenever one changes phase); no
// polling.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";
import type { SyncthingEdit } from "../types/lucent";

let edits: SyncthingEdit[] = [];
let started = false;
const listeners = new Set<() => void>();

function load() {
  void ipc
    .syncthingEdits()
    .then((h) => {
      edits = h;
      listeners.forEach((l) => l());
    })
    .catch(() => undefined);
}

export function useSyncthingEdits(): SyncthingEdit[] {
  if (!started && typeof window !== "undefined") {
    started = true;
    subscribe("syncthing:changed", load);
    load();
  }
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => edits,
  );
}
