// "A Claude session just finished" (Richard, 2026-12-09): the sessions tile notices a session going from working or
// waiting to done on its own poll and marks it here; the bar edge glows green for a while. No extra requests.

import { useSyncExternalStore } from "react";
import type { ClaudeSession } from "../types/lucent";
import { subscribe } from "./ipc";

/** How long the edge stays green after a finish at most. It clears sooner (Richard, 2026-12-09) when a Claude window
 *  comes to the front, when that session starts working again (he answered, from anywhere), or when the sessions
 *  popover opens. */
export const FINISH_GLOW_MS = 2 * 60_000;

let finished: { id: string; title: string; at: number } | null = null;
let listening = false;
const listeners = new Set<() => void>();
const lastState = new Map<string, ClaudeSession["state"]>();

function emit() {
  listeners.forEach((l) => l());
}

/** Feed every poll; the first poll only learns the states (no glow for sessions that were already done). */
export function noteSessions(sessions: ClaudeSession[], nowMs = Date.now()) {
  const first = lastState.size === 0;
  let newest: ClaudeSession | null = null;
  const resumed = finished && sessions.some((s) => s.id === finished?.id && (s.state === "working" || s.state === "waiting"));
  for (const s of sessions) {
    const before = lastState.get(s.id);
    if (!first && s.state === "done" && (before === "working" || before === "waiting")) newest = s;
    lastState.set(s.id, s.state);
  }
  if (newest) {
    finished = { id: newest.id, title: newest.title, at: nowMs };
    emit();
  } else if (resumed) {
    clearFinished();
  }
}

/** The popover was opened: he has seen it. */
export function clearFinished() {
  if (finished) {
    finished = null;
    emit();
  }
}

export function useSessionFinished(): { title: string; at: number } | null {
  if (!listening && typeof window !== "undefined") {
    listening = true;
    subscribe("claude:focused", () => clearFinished());
  }
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => finished,
  );
}
