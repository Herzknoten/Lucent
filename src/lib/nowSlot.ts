// The Now slot (Richard, 2026-12-09): one capsule in the middle of the full bar that shows the single thing that
// matters right now, swapping as the day moves (Live Activities in the bar, calm technology: it stays quiet until
// something needs him). Pure ranking here; NowWidget.tsx draws it.

import type { CalendarEvent, CallState, MediaState, TodoistTask } from "../types/lucent";
import type { SyncProgress } from "./syncProgress";

export type NowKind = "call" | "meeting" | "timer" | "sync" | "task" | "media" | "later" | "clear";

export interface NowTimer {
  /** "Focus 2", "Break", "Timer", "Stopwatch". */
  label: string;
  /** Countdown end (Unix ms); null for a stopwatch counting up from `startedAt`. */
  endsAt: number | null;
  startedAt: number | null;
  /** The whole countdown, for the progress ring. */
  totalMs: number | null;
}

export interface NowItem {
  kind: NowKind;
  /** Higher wins. */
  score: number;
  key: string;
  event?: CalendarEvent;
  /** Meeting: minutes until it starts (negative = under way). */
  startsInMin?: number;
  endsInMin?: number;
  timer?: NowTimer;
  task?: TodoistTask;
  taskCount?: number;
  /** Call: the live state, minutes on the call, and minutes past the scheduled end of its calendar event. */
  call?: CallState;
  callMin?: number;
  /** Sync: Syncthing folders syncing now. */
  sync?: SyncProgress;
  overMin?: number;
}

export interface NowInputs {
  events: CalendarEvent[] | null;
  tasks: TodoistTask[] | null;
  taskTotal: number;
  media: MediaState | null;
  timers: NowTimer[];
  /** Meeting mode (microphone held by a call app); null outside the app or before the first read. */
  call?: CallState | null;
  /** Syncthing folders syncing now, if any. */
  sync?: SyncProgress | null;
}

const MIN = 60_000;

/** Every candidate, most urgent first. The first one is what the bar shows; the popover lists them all. */
export function rankNow(input: NowInputs, nowMs: number): NowItem[] {
  const items: NowItem[] = [];
  const today = new Date(nowMs);
  const dayEnd = new Date(today.getFullYear(), today.getMonth(), today.getDate() + 1).getTime();

  const timed = (input.events ?? [])
    .filter((e) => !e.allDay)
    .map((e) => ({ e, start: Date.parse(e.start), end: Date.parse(e.end) }))
    .filter((x) => Number.isFinite(x.start) && Number.isFinite(x.end) && x.end > nowMs)
    .sort((a, b) => a.start - b.start);

  // Meeting mode: a call app holds the microphone. It outranks everything, and the calendar event it belongs to
  // (the latest one that started by now and overlaps the call) is folded into it rather than shown twice.
  const call = input.call;
  let callEvent: string | null = null;
  if (call?.active) {
    const since = call.sinceMs && call.sinceMs > 0 ? call.sinceMs : nowMs;
    const ev = (input.events ?? [])
      .filter((e) => !e.allDay)
      .map((e) => ({ e, start: Date.parse(e.start), end: Date.parse(e.end) }))
      .filter((x) => x.start <= nowMs + 5 * MIN && x.end >= since - 5 * MIN)
      .sort((a, b) => b.start - a.start)[0];
    callEvent = ev ? `${ev.e.uid}:${ev.start}` : null;
    items.push({
      kind: "call",
      score: 110,
      key: "call",
      call,
      event: ev?.e,
      callMin: Math.max(0, (nowMs - since) / MIN),
      overMin: ev && nowMs > ev.end ? (nowMs - ev.end) / MIN : undefined,
    });
  }

  for (const x of timed) {
    if (callEvent === `${x.e.uid}:${x.start}`) continue;
    const startsIn = (x.start - nowMs) / MIN;
    const endsIn = (x.end - nowMs) / MIN;
    const base = { event: x.e, startsInMin: startsIn, endsInMin: endsIn, key: `event:${x.e.uid}:${x.start}` };
    if (startsIn <= 5) {
      // About to start, or under way: under way ranks below a running timer (he chose to focus inside it).
      items.push({ kind: "meeting", score: startsIn > 0 ? 100 : 70, ...base });
    } else if (startsIn <= 15) {
      items.push({ kind: "meeting", score: 60, ...base });
    } else if (x.start < dayEnd) {
      items.push({ kind: "later", score: 10, ...base });
    }
  }

  input.timers.forEach((timer, i) => {
    if (timer.endsAt !== null && timer.endsAt <= nowMs - MIN) return; // finished a while ago
    items.push({ kind: "timer", score: 80, timer, key: `timer:${i}:${timer.label}` });
  });

  // Long-running work: above the top task (even an overdue one), below a timer or a meeting about to start.
  if (input.sync) {
    items.push({ kind: "sync", score: 55, sync: input.sync, key: "sync" });
  }

  const tasks = input.tasks ?? [];
  if (tasks[0]) {
    items.push({ kind: "task", score: tasks[0].overdue ? 50 : 40, task: tasks[0], taskCount: input.taskTotal, key: `task:${tasks[0].id}` });
  }

  const m = input.media;
  if (m && m.available && m.title && m.status === "Playing") {
    items.push({ kind: "media", score: 20, key: `media:${m.sourceApp}:${m.title}` });
  }

  // Only the next later event, not the whole afternoon.
  let laterSeen = false;
  const kept = items.filter((it) => {
    if (it.kind !== "later") return true;
    if (laterSeen) return false;
    laterSeen = true;
    return true;
  });
  if (kept.length === 0) kept.push({ kind: "clear", score: 0, key: "clear" });
  return kept.sort((a, b) => b.score - a.score);
}

/** "8 min", "1 h 05", "now". */
export function minutesText(min: number): string {
  const m = Math.max(0, Math.round(min));
  if (m === 0) return "now";
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")}`;
}

/** "12:04" or "1:02:04". */
export function clockText(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(s / 3600);
  const mm = String(Math.floor((s % 3600) / 60)).padStart(h ? 2 : 1, "0");
  const ss = String(s % 60).padStart(2, "0");
  return h ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** Running timers saved by the Pomodoro and Clock tiles (their localStorage keys), read without touching them. */
export function readTimers(storage: Pick<Storage, "length" | "key" | "getItem">, nowMs: number): NowTimer[] {
  const out: NowTimer[] = [];
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i);
    if (!key) continue;
    let v: unknown;
    try {
      v = JSON.parse(storage.getItem(key) ?? "null");
    } catch {
      continue;
    }
    if (!v || typeof v !== "object") continue;
    const o = v as Record<string, unknown>;
    if (key.startsWith("winglass.pomodoro.") && o.running === true && typeof o.endsAt === "number") {
      const focus = o.phase === "focus";
      out.push({ label: focus ? `Focus ${typeof o.round === "number" ? o.round : ""}`.trim() : "Break", endsAt: o.endsAt, startedAt: null, totalMs: null });
    } else if (key.startsWith("winglass.clock.timer.")) {
      if (o.kind === "countdown" && typeof o.endsAt === "number" && typeof o.minutes === "number") {
        out.push({ label: "Timer", endsAt: o.endsAt, startedAt: null, totalMs: o.minutes * MIN });
      } else if (o.kind === "stopwatch" && typeof o.startedAt === "number") {
        out.push({ label: "Stopwatch", endsAt: null, startedAt: o.startedAt, totalMs: null });
      }
    }
  }
  // Soonest-ending first; stopwatches last.
  return out.sort((a, b) => (a.endsAt ?? Number.MAX_SAFE_INTEGER) - (b.endsAt ?? Number.MAX_SAFE_INTEGER)).filter((t) => t.endsAt === null || t.endsAt > nowMs - MIN);
}

/** Build 138: which meeting app an event's link belongs to (for its icon), null for none or another service. */
export function meetingApp(e: { join?: string | null; url: string | null; location: string | null }): "zoom" | "meet" | "teams" | null {
  const link = joinLink(e) ?? "";
  if (/^https:\/\/[^/]*zoom\.us\//i.test(link)) return "zoom";
  if (/^https:\/\/meet\.google\.com\//i.test(link)) return "meet";
  if (/^https:\/\/teams\.(microsoft|live)\.com\//i.test(link)) return "teams";
  return null;
}

/** Build 131, « Join from Now »: the event's video link. Google's own join link, else a Zoom / Meet / Teams / Webex
 *  link in its URL or location (pasted invitations put it there), else its URL when that is a web link. */
export function joinLink(e: { join?: string | null; url: string | null; location: string | null }): string | null {
  const meeting = /https:\/\/[^\s<>"')]*(?:zoom\.us\/(?:j|my|w)\/|meet\.google\.com\/|teams\.microsoft\.com\/l\/meetup-join|teams\.live\.com\/meet|webex\.com\/)[^\s<>"')]*/i;
  if (e.join && /^https:\/\//.test(e.join)) return e.join;
  for (const text of [e.url, e.location]) {
    const m = text?.match(meeting);
    if (m) return m[0];
  }
  return e.url && /^https:\/\//.test(e.url) ? e.url : null;
}
