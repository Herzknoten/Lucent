// "A Claude session just finished" (Richard, 2026-12-09): the sessions tile notices a session going from working or
// waiting to done on its own poll and marks it here; the bar edge glows green for a while. No extra requests.

import { useSyncExternalStore } from "react";
import type { ClaudeSession } from "../types/lucent";
import { subscribe } from "./ipc";

/** How long the edge stays green after a finish at most. It clears sooner (Richard, 2026-12-09) when a window showing
 *  that session comes to the front (its popped-out window, matched by title; the Claude app's main window, a browser
 *  tab or a terminal count for any session), after 5 s when such a window was already in front, when that session
 *  starts working again (he answered, from anywhere), or when the sessions popover opens. */
export const FINISH_GLOW_MS = 2 * 60_000;

let finished: { id: string; title: string; at: number } | null = null;
let listening = false;
/** What is in front: a Claude window and the session it shows (null: any). */
let front: { claude: boolean; session: string | null } = { claude: false, session: null };
let seenTimer: ReturnType<typeof setTimeout> | null = null;
/** Already looking at Claude when the session finishes: seen after this long. */
const SEEN_IN_FRONT_MS = 1_500;

const norm = (s: string) => s.toLowerCase().replace(/[…\s]+/g, " ").replace(/\.{3}$/, "").trim();
/** A window title and a session title name the same session: equal, or one cut short of the other (the tile's
 *  titles stop at 60 characters, a window shows the whole name). */
export function sameSession(a: string, b: string): boolean {
  const x = norm(a);
  const y = norm(b);
  return !!x && !!y && (x === y || x.startsWith(y) || y.startsWith(x));
}
let knownTitles: string[] = [];
/** The window in front shows this session: a popped-out window titled with it, any other Claude window (app, tab,
 *  terminal), or a popped-out window whose title matches none of the known sessions (it cannot be told apart, so it
 *  counts: Richard, 2026-12-10, the glow must stop once he is back in the session). */
function showing(title: string): boolean {
  if (!front.claude) return false;
  const session = front.session;
  return session === null || sameSession(session, title) || !knownTitles.some((t) => sameSession(session, t));
}
const listeners = new Set<() => void>();
const lastState = new Map<string, ClaudeSession["state"]>();

function emit() {
  listeners.forEach((l) => l());
}

/** Feed every poll; the first poll only learns the states (no glow for sessions that were already done). */
export function noteSessions(sessions: ClaudeSession[], nowMs = Date.now()) {
  const first = lastState.size === 0;
  knownTitles = sessions.map((s) => s.title);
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
    if (seenTimer) clearTimeout(seenTimer);
    if (showing(newest.title)) {
      const title = newest.title;
      seenTimer = setTimeout(() => {
        seenTimer = null;
        if (finished?.title === title && showing(title)) clearFinished();
      }, SEEN_IN_FRONT_MS);
    }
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
    subscribe("claude:foreground", (f) => {
      front = f;
      if (finished && showing(finished.title)) clearFinished();
    });
  }
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => finished,
  );
}
