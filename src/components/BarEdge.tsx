// The full bar's inner edge (Richard, 2026-12-09), two quiet layers:
//  * Day timeline: a thin track from the morning to midnight, today's calendar events as rounded segments, a dot for
//    now, notches every three hours, free stretches of 90 min or more faintly lit (room for deep work), the run-up to
//    a meeting within the hour, a live meeting filling as it goes. Hovering grows it, shows the hours and a card for
//    the moment under the cursor (the event, or how long is free); a click opens the event (Richard, 2026-12-10).
//  * Edge glow: amber like the dot, only while a Claude session waits on him (until he answers or has its window in
//    front). Nothing else lights it (Richard, 2026-12-22: « so it really only edge glows when it needs a response »):
//    a meeting shows on the timeline, a failed check on the pull requests tile, a focus session on its timer.
// The glow sits on the bar's screen-side edge, the timeline on the inner one. Both switch off from the bar's menu
// (« Bar extras ») or Settings › Bar features, and blank their text while presenting.

import { useEffect, useRef, useState } from "react";
import { useHitRegion } from "../lib/hitRegions";
import { useNow, useProvider, useSettings } from "../lib/hooks";
import { ipc } from "../lib/ipc";
import { openSettings } from "./ui";
import { usePresenting } from "../lib/presenting";
import { useSessionsWaiting } from "../lib/sessionsSignal";
import { TIMELINE_HIDE, timelineDay, type Slot } from "../lib/timeline";
import type { CalendarData, CalendarEvent, DockPosition, TodoistData } from "../types/lucent";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DEEP_WORK = 90 * MIN;

function timeOf(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

export function BarEdge({ position }: { position: DockPosition }) {
  const settings = useSettings();
  const timelineOn = settings?.barTimeline !== false;
  const glowWanted = settings?.edgeGlow !== false;
  // Perf: with both extras off nothing below runs (no clock, no provider reads).
  if (position !== "bottom" && position !== "top") return null;
  if (!timelineOn && !glowWanted) return null;
  return <BarEdgeLayers position={position} timelineOn={timelineOn} glowWanted={glowWanted} />;
}

function BarEdgeLayers({ position, timelineOn, glowWanted }: { position: "bottom" | "top"; timelineOn: boolean; glowWanted: boolean }) {
  const settings = useSettings();
  const presenting = usePresenting();
  const waiting = useSessionsWaiting();
  const nowMs = useNow(30_000);
  const calendar = useProvider<CalendarData>("calendar");
  // Build 131, deadlines on the timeline: Todoist tasks due at a set time today (date-only ones have no place on it).
  const todoist = useProvider<TodoistData>("todoist");
  const glow = glowWanted && !presenting && waiting.length > 0;

  // The live bar never shows sample meetings; the design preview page does.
  const events = calendar.isSample && !location.pathname.includes("__preview") ? [] : calendar.data?.events ?? [];

  const hide = settings?.timelineHide ?? TIMELINE_HIDE;
  const { slots: today, allDay, from, to, midnight } = timelineDay(events, hide, settings?.timelineTomorrow !== false, nowMs);
  // Build 251: a bar without a calendar says so; it used to call every hour free (Richard's new laptop, 2026-12-29).
  const blind = !calendar.isSample && !calendar.data && (calendar.status === "unconfigured" || calendar.status === "error");
  const trouble = calendar.isSample
    ? null
    : calendar.status === "unconfigured"
      ? "Sign in to Google in Settings › Calendar"
      : calendar.data?.googleError ?? (calendar.status === "error" && (calendar.stale || blind) ? calendar.error : null);
  // Free stretches from now on, between the events, until 23:00 (with tomorrow on the track: from 7:00 there).
  const gaps: [number, number][] = [];
  let cursor = nowMs;
  const night = { start: to - HOUR, end: to };
  const asleep = midnight ? [{ start: midnight - HOUR, end: midnight + 7 * HOUR }] : [];
  for (const x of [...today, ...asleep, night].sort((a, b) => a.start - b.start)) {
    if (x.start - cursor >= DEEP_WORK) gaps.push([cursor, x.start]);
    cursor = Math.max(cursor, x.end);
  }

  return (
    <>
    {/* The glow on the screen-side edge, the timeline on the inner one: they never overlap (Richard, 2026-12-09). */}
    {glow && (
      <div aria-hidden className="lb-edge pointer-events-none absolute inset-x-0" data-edge={position === "bottom" ? "bottom" : "top"}>
        <div className="lb-edge-glow" />
      </div>
    )}
    {timelineOn && (
      <DayTimeline edge={position === "bottom" ? "top" : "bottom"} today={today} gaps={blind ? [] : gaps} from={from} to={to} nowMs={nowMs} presenting={presenting} midnight={midnight} allDay={allDay}
        dues={hide.includes("tasks") ? [] : dueMarks(todoist.data?.tasks ?? [], from, to)}
        trouble={trouble} blind={blind} />
    )}
    </>
  );
}

function span(ms: number): string {
  const m = Math.round(Math.abs(ms) / MIN);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
}

/** What the timeline card says about the moment `at`: the event under it, else the free stretch around it. */
export function describe(at: number, today: Slot[], nowMs: number, dayEnd: number): { title: string; detail: string; event?: CalendarEvent } {
  const hit = today.filter((x) => x.start <= at && at < x.end).sort((a, b) => b.start - a.start)[0];
  if (hit) {
    const when = `${timeOf(hit.start)} to ${timeOf(hit.end)}`;
    const rel =
      hit.end <= nowMs ? `ended ${span(nowMs - hit.end)} ago`
      : hit.start <= nowMs ? `now, ${span(hit.end - nowMs)} left`
      : `in ${span(hit.start - nowMs)}`;
    return { title: hit.e.title || "Busy", detail: `${when} · ${rel}${hit.e.location ? ` · ${hit.e.location}` : ""}`, event: hit.e };
  }
  const before = today.filter((x) => x.end <= at).reduce((m, x) => Math.max(m, x.end), -Infinity);
  const after = today.filter((x) => x.start > at).reduce((m, x) => Math.min(m, x.start), Infinity);
  if (at < nowMs) return { title: timeOf(at), detail: "Earlier today, nothing booked" };
  const start = Math.max(before, nowMs);
  const end = Math.min(after, dayEnd);
  const title = after === Infinity ? "Free for the rest of the day" : `Free until ${timeOf(after)}`;
  return { title, detail: `${start === nowMs ? "From now" : `From ${timeOf(start)}`} · ${span(end - start)} open` };
}

/** Pure: the slot's x (0..1 of the track) pulled onto the nearest event edge or free-stretch edge within `snapPx`. */
export function snapTo(frac: number, widthPx: number, edges: number[], from: number, to: number, snapPx = 6): number {
  let best = frac;
  let bestPx = snapPx;
  for (const t of edges) {
    const f = (t - from) / (to - from);
    const d = Math.abs(f - frac) * widthPx;
    if (d <= bestPx) {
      best = f;
      bestPx = d;
    }
  }
  return Math.min(1, Math.max(0, best));
}

/** Pure: the next (dir 1) or previous (dir -1) event start from `at`, if any. */
export function stepEvent(at: number, starts: number[], dir: 1 | -1): number | null {
  const sorted = [...new Set(starts)].sort((a, b) => a - b);
  const hit = dir > 0 ? sorted.find((t) => t > at + MIN / 2) : [...sorted].reverse().find((t) => t < at - MIN / 2);
  return hit ?? null;
}

/** Pure: tasks due at a time of day inside [from, to], as marks (earliest first, at most 12). */
export function dueMarks(tasks: { id: string; content: string; due: string | null; deadline?: string | null }[], from: number, to: number): { id: string; at: number; title: string }[] {
  const out: { id: string; at: number; title: string }[] = [];
  for (const t of tasks) {
    const when = [t.deadline, t.due].find((d): d is string => !!d && d.includes("T"));
    if (!when) continue;
    const at = Date.parse(when);
    if (Number.isFinite(at) && at >= from && at <= to) out.push({ id: t.id, at, title: t.content });
  }
  return out.sort((a, b) => a.at - b.at).slice(0, 12);
}

function DayTimeline(props: { edge: "top" | "bottom"; today: Slot[]; gaps: [number, number][]; from: number; to: number; nowMs: number; presenting: boolean; dues?: { id: string; at: number; title: string }[]; midnight?: number | null; allDay?: Slot[]; trouble?: string | null; blind?: boolean }) {
  const { edge, today, gaps, from, to, nowMs, presenting, trouble } = props;
  const midnight = props.midnight ?? null;
  // Click to open, never hover (Richard, 2026-12-10: the mouse crosses the timeline on the way to every app, so a
  // hover card fired on each pass). Then scrub (Richard, 2026-12-10: « when i click on the timelien then hover and to
  // diff time it would follow … if i click on the wrong tim ei cannot do anything abt it »): the first click opens the
  // card in follow mode, the card follows the pointer along the track or a band around it (snapping to event and free
  // edges); a second click pins it there, another click follows again. ← / → step between events. Esc, a click
  // elsewhere or leaving the band and the card closes it; a pinned card also closes after 8 s. On the card the pointer
  // stops following, so it can be clicked (opens the event).
  const [scrub, setScrub] = useState<{ frac: number; follow: boolean } | null>(null);
  const trackRef = useRef<HTMLDivElement>(null);
  const bandRef = useRef<HTMLDivElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const leaveTimer = useRef(0);
  useHitRegion(bandRef, scrub !== null && !presenting);
  useHitRegion(cardRef, scrub !== null && !presenting);
  const edges = [nowMs, ...today.flatMap((x) => [x.start, x.end]), ...gaps.flat()];
  const fracAt = (clientX: number) => {
    const r = trackRef.current?.getBoundingClientRect();
    if (!r || r.width <= 0) return 0;
    return snapTo((clientX - r.left) / r.width, r.width, edges, from, to);
  };
  const close = () => {
    window.clearTimeout(leaveTimer.current);
    setScrub(null);
  };
  const at = scrub ? from + scrub.frac * (to - from) : 0;
  useEffect(() => {
    if (!scrub) return;
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        const t = stepEvent(at, today.map((x) => x.start), e.key === "ArrowRight" ? 1 : -1);
        if (t !== null) setScrub({ frac: Math.min(1, Math.max(0, (t + MIN - from) / (to - from))), follow: false });
        e.preventDefault();
      }
    };
    const down = (e: PointerEvent) => !(e.target as Element | null)?.closest?.(".lb-timeline, .lb-timeline-card, .lb-timeline-band") && close();
    // A safety net: a pointer that left the window region may never report it.
    const timer = window.setTimeout(close, scrub.follow ? 10_000 : 8000);
    window.addEventListener("keydown", key);
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("blur", close);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", key);
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("blur", close);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scrub, at]);
  // Leaving the band for anything but the card (or the card for anything but the band) closes a following card.
  const leave = (e: React.PointerEvent) => {
    const to = e.relatedTarget as Element | null;
    if (to?.closest?.(".lb-timeline-card, .lb-timeline-band, .lb-timeline")) return;
    window.clearTimeout(leaveTimer.current);
    leaveTimer.current = window.setTimeout(() => setScrub((s) => (s && s.follow ? null : s)), 250);
  };
  const stay = () => window.clearTimeout(leaveTimer.current);
  const click = (e: React.MouseEvent) => {
    if (presenting) return;
    const frac = fracAt(e.clientX);
    setScrub((s) => ({ frac, follow: s ? !s.follow : true }));
  };
  const follow = (e: React.PointerEvent) => {
    stay();
    if (scrub?.follow) setScrub({ frac: fracAt(e.clientX), follow: true });
  };
  const pct = (ms: number) => Math.min(100, Math.max(0, ((ms - from) / (to - from)) * 100));
  // Hour notches every three hours (noon a little stronger).
  const ticks: number[] = [];
  const firstTick = new Date(from);
  firstTick.setMinutes(0, 0, 0);
  for (let t = firstTick.getTime() + HOUR; t < to; t += HOUR) if (new Date(t).getHours() % 3 === 0) ticks.push(t);
  const next = today.find((x) => x.start > nowMs);
  const soon = next && next.start - nowMs <= HOUR ? next : null;

  const info = !scrub || presenting ? null : props.blind ? { title: "No calendar here yet", detail: "Your events cannot show", event: undefined } : describe(at, today, nowMs, to);
  const open = () => {
    if (presenting) return;
    if (info && !info.event && trouble) {
      openSettings("calendar");
      return close();
    }
    if (!info?.event) return;
    void ipc.openTarget(info.event.url ?? "calendar-app").catch(() => undefined);
    close();
  };

  return (
    <div aria-hidden={presenting || undefined} className="lb-edge pointer-events-none absolute inset-x-0" data-edge={edge}>
      <div
        className="lb-timeline pointer-events-auto"
        data-testid="bar-timeline"
        data-pinned={scrub ? "" : undefined}
        data-follow={scrub?.follow ? "" : undefined}
        data-trouble={trouble ? "" : undefined}
        onClick={click}
      >
        <div className="lb-timeline-track" ref={trackRef}>
          <div className="lb-timeline-past" style={{ width: `${pct(nowMs)}%` }} />
          {gaps.map(([a, b]) => (
            <div key={a} className="lb-timeline-gap" style={{ left: `${pct(a)}%`, width: `${pct(b) - pct(a)}%` }} />
          ))}
          {soon && <div className="lb-timeline-leadin" style={{ left: `${pct(nowMs)}%`, width: `${pct(soon.start) - pct(nowMs)}%` }} />}
          {today.map((x) => {
            const live = x.start <= nowMs && nowMs < x.end;
            const done = live ? ((nowMs - x.start) / (x.end - x.start)) * 100 : 0;
            return (
              <div
                key={`${x.e.uid}:${x.start}`}
                className="lb-timeline-event"
                data-live={live ? "" : undefined}
                data-past={x.end <= nowMs ? "" : undefined}
                data-next={x === soon ? "" : undefined}
                style={{ left: `${pct(x.start)}%`, width: `max(4px, ${pct(x.end) - pct(x.start)}%)`, ["--done" as string]: `${done}%` }}
              />
            );
          })}
          {(props.allDay ?? []).length > 0 && <div className="lb-timeline-allday" data-testid="timeline-allday" />}
          {ticks.map((t) => (
            <div key={t} className="lb-timeline-tick" data-noon={new Date(t).getHours() === 12 ? "" : undefined} data-midnight={t === midnight ? "" : undefined} style={{ left: `${pct(t)}%` }}>
              <span>{t === midnight ? new Date(t).toLocaleDateString([], { weekday: "short" }) : new Date(t).toLocaleTimeString([], { hour: "numeric" }).replace(/\s?([AP])M/i, (_, m: string) => m.toLowerCase())}</span>
            </div>
          ))}
          {!presenting &&
            (props.dues ?? []).map((d) => (
              <div key={d.id} className="lb-timeline-due" data-testid="timeline-due" data-past={d.at < nowMs ? "" : undefined} title={`Due ${new Date(d.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}: ${d.title}`} style={{ left: `${pct(d.at)}%` }} />
            ))}
          <div className="lb-timeline-now" style={{ left: `${pct(nowMs)}%` }} />
          {scrub && <div className="lb-timeline-cursor" style={{ left: `${scrub.frac * 100}%` }} />}
        </div>
      </div>
      {scrub && !presenting && (
        // The scrub band: the track plus room around it, so following does not need the pointer on a 5 px line.
        <div
          ref={bandRef}
          className="lb-timeline-band pointer-events-auto"
          data-testid="bar-timeline-band"
          onPointerMove={follow}
          onPointerEnter={stay}
          onPointerLeave={leave}
          onClick={click}
        />
      )}
      {info && scrub && (
        <div
          ref={cardRef}
          className="lb-timeline-card pointer-events-auto"
          data-edge={edge}
          data-clickable={info.event || trouble ? "" : undefined}
          data-testid="bar-timeline-card"
          onClick={open}
          onPointerEnter={stay}
          onPointerLeave={leave}
          style={{ left: `clamp(130px, calc(10px + ${scrub.frac} * (100% - 20px)), calc(100% - 130px))` }}
        >
          <div className="lb-timeline-card-time">{midnight && at >= midnight ? "Tomorrow, " : ""}{timeOf(at)}{scrub.follow ? "" : " · pinned"}</div>
          <div className="lb-timeline-card-title">{info.title}</div>
          <div className="lb-timeline-card-detail">{info.detail}</div>
          {(props.allDay ?? []).filter((x) => x.start <= at && at < x.end).slice(0, 3).map((x) => (
            <div key={x.e.uid} className="lb-timeline-card-detail">All day: {x.e.title || "Busy"}</div>
          ))}
          {trouble && !info.event && <div className="lb-timeline-card-trouble">{trouble}</div>}
        </div>
      )}
    </div>
  );
}
