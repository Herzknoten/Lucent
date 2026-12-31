// What the bar's day timeline shows (build 251, Richard: « where do i select which event kinds to be shown on the
// timeline »). Pure: BarEdge.tsx draws it, scripts/check-timeline.mjs checks it.

import type { CalendarEvent } from "../types/lucent";

export type TimelineKind = "meetings" | "own" | "invites" | "free" | "allDay" | "tasks";

/** In menu order. Every event is of exactly one kind (`kindOf`); « tasks » are Todoist's due times. */
export const TIMELINE_KINDS: { id: TimelineKind; label: string }[] = [
  { id: "meetings", label: "Meetings with others" },
  { id: "own", label: "My own events" },
  { id: "invites", label: "Invitations not answered" },
  { id: "free", label: "Events marked free" },
  { id: "allDay", label: "All-day events" },
  { id: "tasks", label: "Todoist tasks with a time" },
];

/** All-day events have no place among the hours, so they start off; everything else shows. */
export const TIMELINE_HIDE: TimelineKind[] = ["allDay"];

export function toggleKind(hide: string[] | undefined, kind: TimelineKind): string[] {
  const now = hide ?? TIMELINE_HIDE;
  return now.includes(kind) ? now.filter((k) => k !== kind) : [...now, kind];
}

const HOUR = 3_600_000;
/** From here on an evening with nothing left makes room for tomorrow. */
const EVENING = 18;

export function kindOf(e: CalendarEvent): Exclude<TimelineKind, "tasks"> {
  if (e.allDay) return "allDay";
  if (e.unanswered) return "invites";
  if (e.free) return "free";
  return e.withOthers || e.join ? "meetings" : "own";
}

export type Slot = { e: CalendarEvent; start: number; end: number };

export interface TimelineDay {
  slots: Slot[];
  /** All-day events of the days shown. */
  allDay: Slot[];
  from: number;
  to: number;
  /** Midnight inside the track, when tomorrow shows too. */
  midnight: number | null;
}

/** Today from 7:00 (or earlier) to midnight; in an evening with nothing left, from now to the end of tomorrow. */
export function timelineDay(events: CalendarEvent[], hide: readonly string[], tomorrow: boolean, nowMs: number): TimelineDay {
  const now = new Date(nowMs);
  const midnightAfter = (days: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days).getTime();
  const [start, end, end2] = [midnightAfter(0), midnightAfter(1), midnightAfter(2)];
  const all = events
    .filter((e) => !hide.includes(kindOf(e)))
    .map((e) => ({ e, start: Date.parse(e.start), end: Math.max(Date.parse(e.end) || 0, Date.parse(e.start)) }))
    .filter((x) => Number.isFinite(x.start))
    .sort((a, b) => a.start - b.start);
  const within = (a: number, b: number) => all.filter((x) => x.start < b && (x.end > a || x.start >= a));
  const timed = (list: Slot[]) => list.filter((x) => !x.e.allDay);
  const today = timed(within(start, end));
  const ahead = tomorrow && now.getHours() >= EVENING && !today.some((x) => x.end > nowMs) && timed(within(end, end2)).length > 0;
  const from = ahead ? nowMs - HOUR : Math.min(start + 7 * HOUR, today[0]?.start ?? Infinity, nowMs - HOUR);
  const to = ahead ? end2 : end;
  const shown = within(ahead ? from : start, to);
  return { slots: timed(shown), allDay: shown.filter((x) => x.e.allDay), from, to, midnight: ahead ? end : null };
}
