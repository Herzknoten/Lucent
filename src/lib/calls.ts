// Meeting mode (Richard, 2026-12-09): the backend watches who holds the microphone and camera and pushes
// "call:state" on change (no polling). One store for every window; the mute button patches it at once.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";
import type { CallState } from "../types/lucent";

let state: CallState | null = null;
let started = false;
const listeners = new Set<() => void>();

function set(next: CallState | null) {
  state = next;
  listeners.forEach((l) => l());
}

function start() {
  if (started || typeof window === "undefined") return;
  started = true;
  subscribe("call:state", (s) => set(s));
  void ipc
    .callState()
    .then((s) => state === null && set(s))
    .catch(() => undefined);
}

export function useCallState(): CallState | null {
  start();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/** Flip Windows' microphone mute and show the result right away (the watcher only re-reads mute on its own beat). */
export function toggleCallMute(): Promise<void> {
  // Build 118: in a Zoom call, Zoom's own Mute button (Richard: « mute the zoom mic instead »).
  // Tried whenever the call is Zoom, even if Zoom's state was not read yet; Windows' mute only if Zoom's button
  // cannot be pressed.
  if (state?.zoomMuted != null || state?.app === "Zoom") return toggleZoom("audio").catch(() => windowsMute());
  return windowsMute();
}

function windowsMute(): Promise<void> {
  const want = !(state?.muted ?? false);
  return ipc.micSetMute(want).then((m) => {
    if (state) set({ ...state, muted: m.muted });
  });
}

/** Press Zoom's Mute/Unmute or Start/Stop Video; the backend answers with the state Zoom shows afterwards. */
export function toggleZoom(what: "audio" | "video" | "share" | "leave"): Promise<void> {
  return ipc.zoomToggle(what).then((s) => set(s));
}
