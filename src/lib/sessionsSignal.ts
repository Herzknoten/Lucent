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
/** Sessions whose turn ended with a reply he has not looked at yet (Richard, 2026-12-10: the dots were only green and
 *  grey; « needs you » must stand out, and never green while still working). Cleared by the same rules as the glow:
 *  that session's window comes to the front, it starts working again, or its row in the list is opened. */
let unread: ReadonlyMap<string, string> = new Map();
function setUnread(next: Map<string, string>) {
  unread = next;
  emit();
}

function emit() {
  listeners.forEach((l) => l());
}

/** Feed every poll; the first poll only learns the states (no glow for sessions that were already done). */
export function noteSessions(sessions: ClaudeSession[], nowMs = Date.now()) {
  const first = lastState.size === 0;
  knownTitles = sessions.map((s) => s.title);
  let newest: ClaudeSession | null = null;
  const resumed = finished && sessions.some((s) => s.id === finished?.id && (s.state === "working" || s.state === "waiting"));
  const nextUnread = new Map(unread);
  for (const s of sessions) {
    const before = lastState.get(s.id);
    if (!first && s.state === "done" && (before === "working" || before === "waiting")) {
      newest = s;
      nextUnread.set(s.id, s.title);
    }
    if (s.state === "working" || s.state === "waiting" || s.state === "idle") nextUnread.delete(s.id);
    lastState.set(s.id, s.state);
  }
  for (const id of nextUnread.keys()) if (!sessions.some((s) => s.id === id)) nextUnread.delete(id);
  if (nextUnread.size !== unread.size || [...nextUnread.keys()].some((k) => !unread.has(k))) setUnread(nextUnread);
  if (newest) {
    finished = { id: newest.id, title: newest.title, at: nowMs };
    emit();
    if (seenTimer) clearTimeout(seenTimer);
    if (showing(newest.title)) {
      const title = newest.title;
      seenTimer = setTimeout(() => {
        seenTimer = null;
        if (finished?.title === title && showing(title)) clearFinished();
        markSeenInFront();
      }, SEEN_IN_FRONT_MS);
    }
  } else if (resumed) {
    clearFinished();
  }
}

/** Drops the unread replies of sessions whose window is in front. */
function markSeenInFront() {
  const left = new Map([...unread].filter(([, title]) => !showing(title)));
  if (left.size !== unread.size) setUnread(left);
}

/** He opened that session (its row in the list). */
export function markRead(id: string) {
  if (!unread.has(id)) return;
  const left = new Map(unread);
  left.delete(id);
  setUnread(left);
}

/** The ids whose reply waits to be read. */
export function useUnread(): ReadonlyMap<string, string> {
  startListening();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => unread,
  );
}

/** The dot's look: amber « needs you » for a permission prompt or a question (ringed) and for an unread reply (solid);
 *  grey pulse while working; solid grey once read; hollow when idle. Green is the edge glow's, not a dot's. */
export function dotState(s: ClaudeSession, unreadIds: ReadonlyMap<string, string>): "waiting" | "reply" | "working" | "seen" | "idle" {
  if (s.state === "done") return unreadIds.has(s.id) ? "reply" : "seen";
  return s.state;
}

/** The popover was opened: he has seen it. */
export function clearFinished() {
  if (finished) {
    finished = null;
    emit();
  }
}

function startListening() {
  if (!listening && typeof window !== "undefined") {
    listening = true;
    subscribe("claude:foreground", (f) => {
      front = f;
      if (finished && showing(finished.title)) clearFinished();
      markSeenInFront();
    });
  }
}

export function useSessionFinished(): { title: string; at: number } | null {
  startListening();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => finished,
  );
}
