// The clock flyout's schedule (Richard, 2026-12-10: « the clock widget to be able to show my schedule when i open
// that connects to the google calendar api and im able to turn on and off select calendars and find best design »).
//
// Design: a week strip (today and the next six days, dots in the calendars' colors) over that day's agenda.
// All-day items sit as chips on top; timed items are rows with the calendar's color bar. On today a « now » line
// sits between what is over and what is next, and says how long you are free. The event in progress gets a fill
// for how far it has run; the next one says « in 12 min ». A Join button appears on a meeting with a video link
// from 10 minutes before it starts until it ends. Presenting mode keeps the shape and hides the titles.
// The calendars are Google's, filtered by the backend (so the bar's timeline follows the same switches).

import { Bell, CalendarDays, ChevronDown, ExternalLink, Video } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { openSettings } from "../components/ui";
import { formatTime } from "../lib/format";
import { useNow, useProvider } from "../lib/hooks";
import { errorMessage, ipc } from "../lib/ipc";
import { usePresenting } from "../lib/presenting";
import type { CalendarData, CalendarEvent, GoogleCalendarInfo } from "../types/lucent";
import { calendarColor } from "./CalendarWidget";

const DAY = 86_400_000;
const JOIN_EARLY_MS = 10 * 60_000;
const VIDEO = /https?:\/\/[^\s"<>]*(?:meet\.google\.com|zoom\.us\/j|zoom\.us\/my|teams\.microsoft\.com\/l\/meetup-join|teams\.live\.com\/meet|webex\.com\/meet)[^\s"<>]*/i;

export function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** The event's video link: Google's own, else one found in the location or link (ICS feeds). */
export function joinLink(e: CalendarEvent): string | null {
  if (e.join) return e.join;
  return `${e.location ?? ""} ${e.url ?? ""}`.match(VIDEO)?.[0] ?? null;
}

export const colorOf = (e: CalendarEvent) => e.color ?? calendarColor(e.calendar);

/** Events touching the day that starts at `day`: all-day first, then timed by start. */
export function eventsOn(events: CalendarEvent[], day: number): { allDay: CalendarEvent[]; timed: CalendarEvent[] } {
  const end = day + DAY;
  const touching = events.filter((e) => {
    const s = Date.parse(e.start);
    const f = Math.max(Date.parse(e.end) || s, s);
    return s < end && (f > day || (f === s && s >= day));
  });
  return {
    allDay: touching.filter((e) => e.allDay),
    timed: touching.filter((e) => !e.allDay).sort((a, b) => Date.parse(a.start) - Date.parse(b.start) || Date.parse(a.end) - Date.parse(b.end)),
  };
}

/** Minutes free from `now` until the next timed event that blocks time (not « free », not over), or null when
 *  nothing else is on today. 0 while something is in progress. */
export function freeMinutes(timed: CalendarEvent[], now: number): number | null {
  const busy = timed.filter((e) => !e.free && Date.parse(e.end) > now);
  if (busy.some((e) => Date.parse(e.start) <= now)) return 0;
  const next = busy[0];
  return next ? Math.round((Date.parse(next.start) - now) / 60_000) : null;
}

export function span(min: number): string {
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m ? `${h} h ${m} min` : `${h} h`;
}

function dayLabel(day: number, today: number): string {
  if (day === today) return "Today";
  if (day === today + DAY) return "Tomorrow";
  return new Date(day).toLocaleDateString(undefined, { weekday: "long", month: "short", day: "numeric" });
}

function open(e: CalendarEvent) {
  void ipc.openTarget(e.url ?? "calendar-app").catch(() => undefined);
}

function JoinButton({ href }: { href: string }) {
  return (
    <button
      type="button"
      className="lb-focus flex h-6 shrink-0 items-center gap-1 rounded-md border-none px-2 text-[11px] font-semibold"
      style={{ background: "var(--lb-accent)", color: "#fff" }}
      onClick={(ev) => {
        ev.stopPropagation();
        void ipc.openTarget(href).catch(() => undefined);
      }}
    >
      <Video size={12} strokeWidth={2.4} />
      Join
    </button>
  );
}

function Row({ e, now, presenting, isNext }: { e: CalendarEvent; now: number; presenting: boolean; isNext: boolean }) {
  // « Next up » is the now line just above it (« Free for 40 min »); the row itself only gets bolder time.
  const s = Date.parse(e.start);
  const f = Date.parse(e.end);
  const live = s <= now && now < f;
  const past = f <= now;
  const link = joinLink(e);
  const joinable = !!link && now >= s - JOIN_EARLY_MS && now < f;
  const done = live ? Math.min(1, (now - s) / Math.max(1, f - s)) : 0;
  const color = colorOf(e);
  const sub = [e.location && !VIDEO.test(e.location) ? e.location : null, e.calendar].filter(Boolean).join(" · ");
  return (
    <button
      type="button"
      className="lb-row lb-focus relative flex w-full items-stretch gap-2 overflow-hidden rounded-lg border-none bg-transparent px-1.5 py-1 text-start"
      style={{ opacity: past ? 0.5 : 1, background: live ? `color-mix(in srgb, ${color} 14%, transparent)` : undefined }}
      onClick={() => open(e)}
      title={presenting ? undefined : e.title}
      data-testid="schedule-row"
    >
      {live && <span aria-hidden className="absolute inset-y-0 start-0" style={{ width: `${done * 100}%`, background: `color-mix(in srgb, ${color} 10%, transparent)` }} />}
      <span aria-hidden className="relative w-[3px] shrink-0 rounded-full" style={{ background: color, opacity: e.free ? 0.45 : 1 }} />
      <span className="relative w-[58px] shrink-0 pt-px text-[11px] tabular-nums leading-tight lb-muted" style={isNext ? { color: "var(--lb-text)", fontWeight: 600 } : undefined}>
        {formatTime(new Date(s))}
        <br />
        <span className="lb-faint">{formatTime(new Date(f))}</span>
      </span>
      <span className="relative min-w-0 flex-1 leading-tight">
        <span className="block truncate text-[12.5px] font-semibold">{presenting ? "Busy" : e.title}</span>
        <span className="block truncate text-[11px] lb-faint">
          {live ? `Now · ${span(Math.max(1, Math.round((f - now) / 60_000)))} left` : presenting ? "" : sub}
        </span>
      </span>
      {joinable ? <JoinButton href={link!} /> : link && !past ? <Video size={12} className="relative mt-1 shrink-0 lb-faint" aria-label="has a video link" /> : null}
    </button>
  );
}

function NowLine({ free }: { free: number | null }) {
  return (
    <div className="flex items-center gap-2 px-1.5 py-0.5" data-testid="schedule-now">
      <span className="h-[7px] w-[7px] shrink-0 rounded-full" style={{ background: "var(--lb-red)" }} />
      <span className="h-px flex-1" style={{ background: "var(--lb-red)", opacity: 0.55 }} />
      <span className="shrink-0 text-[10.5px] font-semibold" style={{ color: "var(--lb-red)" }}>
        {free === null ? "Free for the rest of the day" : free > 0 ? `Free for ${span(free)}` : "Now"}
      </span>
    </div>
  );
}

/** Google's calendars with a switch each. `onChange` runs after a switch is saved. */
export function GoogleCalendarToggles({ dense }: { dense?: boolean }) {
  const [cals, setCals] = useState<GoogleCalendarInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    void ipc.googleCalendars().then(setCals, (e) => setError(errorMessage(e)));
  }, []);
  const toggle = (c: GoogleCalendarInfo) => {
    setCals((list) => list?.map((x) => (x.id === c.id ? { ...x, shown: !c.shown } : x)) ?? null);
    void ipc.setGoogleCalendarShown(c.id, !c.shown).catch((e) => setError(errorMessage(e)));
  };
  if (error) return <div className="px-1.5 text-[11.5px]" style={{ color: "var(--lb-amber)" }}>{error}</div>;
  if (!cals) return <div className="px-1.5 text-[11.5px] lb-muted">Loading calendars…</div>;
  return (
    <div className={dense ? "flex flex-col" : "flex flex-col gap-0.5"} data-testid="google-calendars">
      {cals.map((c) => (
        <label key={c.id} className="lb-row flex cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-[12px]">
          <input type="checkbox" checked={c.shown} onChange={() => toggle(c)} style={{ accentColor: c.color ?? "var(--lb-accent)" }} />
          <span className="h-[9px] w-[9px] shrink-0 rounded-[3px]" style={{ background: c.color ?? "var(--lb-accent)" }} />
          <span className="min-w-0 flex-1 truncate">{c.name}</span>
          {c.primary && <span className="text-[10px] lb-faint">primary</span>}
        </label>
      ))}
    </div>
  );
}

export function ClockSchedule({ listMax = "max(200px, calc(100vh - 370px))" }: { listMax?: string }) {
  const view = useProvider<CalendarData>("calendar");
  const presenting = usePresenting();
  const now = useNow(30_000);
  const today = startOfDay(now);
  const [day, setDay] = useState(today);
  const [picking, setPicking] = useState(false);
  const [google, setGoogle] = useState<{ hasClient: boolean; signedIn: boolean } | null>(null);
  const events = useMemo(() => view.data?.events ?? [], [view.data]);

  // Opening the flyout is the moment to be current: refresh unless the feed is under a minute old.
  useEffect(() => {
    if (view.isSample) return;
    void ipc.googleCalendarStatus().then(setGoogle).catch(() => undefined);
    if (!view.fetchedAt || Date.now() - view.fetchedAt > 60_000) void ipc.refreshProvider("calendar").catch(() => undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const week = Array.from({ length: 7 }, (_, i) => {
    const d = new Date(today);
    d.setDate(d.getDate() + i);
    return d.getTime();
  });
  const { allDay, timed } = eventsOn(events, day);
  const isToday = day === today;
  const free = isToday ? freeMinutes(timed, now) : null;
  const nowAt = isToday ? timed.findIndex((e) => Date.parse(e.start) > now) : -1;
  const nextUid = isToday ? timed.find((e) => Date.parse(e.start) > now)?.uid : undefined;
  const unconfigured = !view.data && (view.status === "unconfigured" || view.status === "loading");

  if (unconfigured) {
    return (
      <button
        type="button"
        className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none px-2 py-2 text-start"
        style={{ background: "var(--lb-track)" }}
        onClick={() => openSettings("calendar")}
        data-testid="schedule-connect"
      >
        <CalendarDays size={18} style={{ color: "var(--lb-accent)" }} />
        <span className="min-w-0 leading-tight">
          <span className="block text-[12.5px] font-semibold">Show your schedule here</span>
          <span className="block text-[11px] lb-muted">Connect Google Calendar in Settings › Calendar</span>
        </span>
      </button>
    );
  }

  return (
    <div className="flex flex-col gap-1.5" data-testid="clock-schedule">
      <div className="flex gap-1" role="tablist">
        {week.map((d) => {
          const on = eventsOn(events, d);
          const dots = [...new Set([...on.allDay, ...on.timed].map(colorOf))].slice(0, 3);
          const active = d === day;
          const date = new Date(d);
          return (
            <button
              key={d}
              type="button"
              role="tab"
              aria-selected={active}
              className="lb-focus flex min-w-0 flex-1 flex-col items-center rounded-lg border-none py-1 leading-tight"
              style={{ background: active ? "var(--lb-accent)" : "var(--lb-track)", color: active ? "#fff" : undefined }}
              onClick={() => setDay(d)}
            >
              <span className="text-[9.5px] font-semibold uppercase" style={{ opacity: active ? 0.9 : 0.6 }}>
                {d === today ? "Today" : date.toLocaleDateString(undefined, { weekday: "short" })}
              </span>
              <span className="text-[13px] font-semibold tabular-nums">{date.getDate()}</span>
              <span className="flex h-[5px] gap-[2px]">
                {dots.map((c) => (
                  <span key={c} className="h-[4px] w-[4px] rounded-full" style={{ background: active ? "#fff" : c }} />
                ))}
              </span>
            </button>
          );
        })}
      </div>

      <div className="flex items-baseline justify-between px-1.5">
        <span className="text-[12px] font-semibold">{dayLabel(day, today)}</span>
        <span className="text-[11px] lb-muted">
          {timed.length + allDay.length === 0 ? "Nothing scheduled" : `${timed.length + allDay.length} event${timed.length + allDay.length === 1 ? "" : "s"}`}
        </span>
      </div>

      {allDay.length > 0 && (
        <div className="flex flex-wrap gap-1 px-1">
          {allDay.map((e) => (
            <button
              key={e.uid}
              type="button"
              className="lb-focus max-w-full truncate rounded-md border-none px-2 py-0.5 text-[11.5px] font-semibold"
              style={{ background: `color-mix(in srgb, ${colorOf(e)} 22%, transparent)`, borderInlineStart: `3px solid ${colorOf(e)}` }}
              onClick={() => open(e)}
              title={presenting ? undefined : e.title}
            >
              {presenting ? "All day" : e.title}
            </button>
          ))}
        </div>
      )}

      {/* Grows with the room the dock window gives (75 % of the screen since 2.1.5-80; Richard: « make the height
          longer »); the clock, week strip and tools stay put and only the agenda scrolls. */}
      <div className="lb-thin-scroll flex flex-col overflow-y-auto" style={{ maxHeight: listMax }} data-testid="schedule-list">
        {timed.map((e, i) => (
          <div key={e.uid}>
            {i === nowAt && <NowLine free={free} />}
            <Row e={e} now={now} presenting={presenting} isNext={e.uid === nextUid} />
          </div>
        ))}
        {isToday && (nowAt === -1 || timed.length === 0) && !timed.some((e) => Date.parse(e.start) <= now && now < Date.parse(e.end)) && <NowLine free={null} />}
        {!isToday && timed.length === 0 && allDay.length === 0 && <div className="px-1.5 py-2 text-[11.5px] lb-faint">A free day.</div>}
      </div>

      {view.data?.googleError && <div className="px-1.5 text-[11px]" style={{ color: "var(--lb-amber)" }}>{view.data.googleError}</div>}
      {view.status === "error" && view.error && <div className="px-1.5 text-[11px]" style={{ color: "var(--lb-amber)" }}>{view.stale ? `Not updating, ${view.stale}: ` : ""}{view.error}</div>}

      {picking && google?.signedIn && (
        <div className="rounded-lg py-1" style={{ background: "var(--lb-track)" }}>
          <GoogleCalendarToggles dense />
        </div>
      )}

      <div className="flex items-center gap-1">
        {google?.signedIn && (
          <button type="button" className="lb-icon-btn lb-focus flex h-7 items-center gap-1 px-2 text-[11.5px] font-semibold" aria-expanded={picking} onClick={() => setPicking((p) => !p)} data-testid="schedule-calendars">
            Calendars
            <ChevronDown size={12} style={{ transform: picking ? "rotate(180deg)" : undefined, transition: "transform 150ms" }} />
          </button>
        )}
        <span className="flex-1" />
        <button
          type="button"
          className="lb-icon-btn lb-focus flex h-7 items-center gap-1 px-2 text-[11.5px]"
          onClick={() => void ipc.openTarget(google?.signedIn ? "https://calendar.google.com/calendar/r/day" : "calendar-app").catch(() => undefined)}
          title="Open the calendar"
        >
          <ExternalLink size={12} />
          Calendar
        </button>
        <button type="button" className="lb-icon-btn lb-focus flex h-7 w-7 items-center justify-center" onClick={() => void ipc.openTarget("notification-center").catch(() => undefined)} title="Notifications (Win+N)" aria-label="Notifications">
          <Bell size={13} />
        </button>
      </div>
    </div>
  );
}
