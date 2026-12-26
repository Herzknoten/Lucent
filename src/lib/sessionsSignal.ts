// "A Claude session just finished" (Richard, 2026-12-09): the sessions tile notices a session going from working or
// waiting to done on its own poll and marks it here; the bar edge glows green for a while. No extra requests.

import { useSyncExternalStore } from "react";
import type { ClaudeSession } from "../types/lucent";
import { ipc, subscribe } from "./ipc";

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
export function noteSessions(sessions: ClaudeSession[], nowMs = Date.now(), remoteIsOld = false) {
  latest = sessions;
  latestRemoteOld = remoteIsOld;
  refreshWaiting();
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

let latest: ClaudeSession[] | null = null;
/** rec-dev stopped answering: its rows are old, so whether one still waits is not known. */
let latestRemoteOld = false;
let lastJump: { id: string; at: number } | null = null;
/** A second press within this long goes to the next session instead of the same one. */
const CYCLE_MS = 20_000;

/** Pure: the sessions that need him, the one waiting longest first: a question or a permission prompt only. A session
 *  that just finished does NOT need him (Richard, 2026-12-13: « the installation session is yellow when it is not, it
 *  just finished and doesn't need me »; it was amber and counted until he opened it). */
export function needsYou(sessions: ClaudeSession[], _unreadIds?: ReadonlyMap<string, string>): ClaudeSession[] {
  return sessions.filter((s) => s.state === "waiting").sort((a, b) => b.idleS - a.idleS);
}

/** Pure: finished with a reply he has not looked at, newest first. Shown as a bright dot, never as « needs you ». */
export function unreadReplies(sessions: ClaudeSession[], unreadIds: ReadonlyMap<string, string>): ClaudeSession[] {
  return sessions.filter((s) => s.state === "done" && unreadIds.has(s.id)).sort((a, b) => a.idleS - b.idleS);
}

/** Pure: which session a press goes to: the longest-waiting one, or the one after the last jump when pressed again soon. */
export function pickJump(list: ClaudeSession[], last: { id: string; at: number } | null, nowMs: number): ClaudeSession | null {
  if (list.length === 0) return null;
  if (last && nowMs - last.at < CYCLE_MS) {
    const i = list.findIndex((s) => s.id === last.id);
    if (i >= 0) return list[(i + 1) % list.length];
  }
  return list[0];
}

/** Win+Alt+C (Richard, 2026-12-10: « i might need a few tries to know which one truly needs me »): bring up the
 *  session that has waited longest for him; pressing again within 20 s goes to the next one. */
async function jump() {
  const sessions = latest ?? (await ipc.claudeSessions().then((d) => d.sessions).catch(() => []));
  // Those that wait on him first; with none, the replies he has not read yet.
  const waiting = needsYou(sessions, unread);
  const list = waiting.length > 0 ? waiting : unreadReplies(sessions, unread);
  const target = pickJump(list, lastJump, Date.now());
  if (!target) {
    void ipc.pushToast({ id: `sessions-jump-${Date.now()}`, kind: "system", title: "No Claude session needs you", subtitle: "Nothing is waiting on a reply or a question" }).catch(() => undefined);
    return;
  }
  lastJump = { id: target.id, at: Date.now() };
  await openSession(target);
}

/** The id the Claude app's claude://code/<id> link opens: its local id, else its cloud / Remote Control id (from the
 *  entry, its bridge id or its claude.ai/code URL). */
export function appId(s: ClaudeSession): string | null {
  const cloud = /^(session|cse)_[A-Za-z0-9_-]{1,128}$/;
  const fromUrl = s.url?.match(/\/code\/((?:session|cse)_[A-Za-z0-9_-]+)/)?.[1];
  return s.desktop ?? [s.bridge, fromUrl, s.id].find((v): v is string => !!v && cloud.test(v)) ?? null;
}

/** Brings up a session in the Claude app or its own window, never a browser. When only the app could be brought up,
 *  a toast names the session to pick there. */
export async function openSession(s: ClaudeSession) {
  try {
    const how = await ipc.focusClaudeSession(s.title, appId(s), s.state === "waiting");
    markRead(s.id);
    if (how === "app") void ipc.pushToast({ id: `sessions-open-${Date.now()}`, kind: "system", title: `Couldn't find « ${s.title} » in Claude`, subtitle: "The Claude app is in front: pick it in the sidebar" }).catch(() => undefined);
  } catch (e) {
    void ipc.pushToast({ id: `sessions-open-${Date.now()}`, kind: "system", title: s.title, subtitle: String(e) }).catch(() => undefined);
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

// Build 161 (Richard, 2026-12-16: « edge glow should not be there to annoyingly tell me something is finished, the
// purpose is to tell me that it is waiting on me »; and the glow was green while every dot was grey). The edge now
// glows for exactly what makes a dot amber: a session waiting on him. Not while that session's window is in front.
let waitingTitles: readonly string[] = [];
/** Pure: the titles the edge glows for. rec-dev's rows do not count while they are old (their dots are dimmed). */
export function glowTitles(sessions: ClaudeSession[], inFront: (title: string) => boolean, remoteIsOld = false): string[] {
  return glowSessions(sessions, inFront, remoteIsOld).map((s) => s.title);
}
function glowSessions(sessions: ClaudeSession[], inFront: (title: string) => boolean, remoteIsOld: boolean): ClaudeSession[] {
  return needsYou(sessions).filter((s) => !inFront(s.title) && !(remoteIsOld && !s.local));
}
/** The first of `waitingTitles`. */
let firstWaiting: ClaudeSession | null = null;
/** Brings up the session the bar names as waiting, not whichever `jump` would pick. */
export async function openWaiting() {
  if (!firstWaiting) return jump();
  lastJump = { id: firstWaiting.id, at: Date.now() };
  await openSession(firstWaiting);
}
function refreshWaiting() {
  const sessions = glowSessions(latest ?? [], showing, latestRemoteOld);
  firstWaiting = sessions[0] ?? null;
  const next = sessions.map((s) => s.title);
  if (next.length !== waitingTitles.length || next.some((t, i) => t !== waitingTitles[i])) {
    waitingTitles = next;
    emit();
  }
}
/** Sessions waiting on him that he is not looking at. */
export function useSessionsWaiting(): readonly string[] {
  startListening();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => waitingTitles,
  );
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
      refreshWaiting();
    });
    subscribe("sessions:jump", () => void jump());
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
