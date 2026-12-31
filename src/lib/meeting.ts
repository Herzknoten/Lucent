// Meeting mode (Richard, 2026-12-13): on while a call app holds the microphone or Granola records, off 30 s after;
// the backend (`meeting.rs`) decides and pushes "meeting:changed". While on, Herzbar stays quiet (`meetingQuiet`).

import { useSyncExternalStore } from "react";
import { ipc, subscribe, type MeetingState } from "./ipc";

let state: MeetingState | null = null;
let started = false;
const listeners = new Set<() => void>();

function set(next: MeetingState) {
  state = next;
  if (typeof document !== "undefined") {
    if (next.on) document.documentElement.dataset.meeting = "";
    else delete document.documentElement.dataset.meeting;
  }
  listeners.forEach((l) => l());
}

export function startMeeting(): void {
  if (started || typeof window === "undefined") return;
  started = true;
  subscribe("meeting:changed", (s) => set(s));
  void ipc
    .meetingState()
    .then((s) => state === null && set(s))
    .catch(() => undefined);
}

export function useMeeting(): MeetingState | null {
  startMeeting();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/** No toasts, popups or chimes right now. */
export function meetingQuiet(): boolean {
  startMeeting();
  return state?.on ?? false;
}

/** `true` on, `false` off for this meeting, `null` automatic. */
export function setMeeting(manual: boolean | null): void {
  void ipc
    .meetingSet(manual)
    .then(set)
    .catch(() => undefined);
}
