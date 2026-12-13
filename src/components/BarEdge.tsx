// The full bar's inner edge (Richard, 2026-12-09), two quiet layers:
//  * Day timeline: a thin track from the morning to midnight, today's calendar events as rounded segments, a dot for
//    now, notches every three hours, free stretches of 90 min or more faintly lit (room for deep work), the run-up to
//    a meeting within the hour, a live meeting filling as it goes. Hovering grows it, shows the hours and a card for
//    the moment under the cursor (the event, or how long is free); a click opens the event (Richard, 2026-12-10).
//  * Edge glow: one soft colour for the most urgent signal: a meeting about to start (amber, breathing), a failed
//    check on an open pull request (red), a focus session (accent), a Claude session that just finished (green, until a Claude window is in front or the session resumes, 2 min at most). Calm by default: nothing, most of the time.
// The glow sits on the bar's screen-side edge, the timeline on the inner one. Both switch off from the bar's menu
// (« Bar extras ») or Settings › Bar features, and blank their text while presenting.

import { useEffect, useRef, useState } from "react";
import { useHitRegion } from "../lib/hitRegions";
import { useNow, useProvider, useSettings } from "../lib/hooks";
import { ipc } from "../lib/ipc";
import { readTimers } from "../lib/nowSlot";
import { usePresenting } from "../lib/presenting";
import { FINISH_GLOW_MS, useSessionFinished } from "../lib/sessionsSignal";
import type { CalendarData, CalendarEvent, DockPosition, GithubPrsData, TodoistData } from "../types/lucent";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DEEP_WORK = 90 * MIN;

export type GlowSignal = { kind: "meeting" | "claude" | "ci" | "focus"; label: string } | null;

/** The one signal the edge shows, most urgent first. */
export function pickGlow(
  events: CalendarEvent[],
  prs: GithubPrsData | null,
  focusing: boolean,
  nowMs: number,
  finished: { title: string; at: number } | null = null,
): GlowSignal {
  const soon = events.find((e) => {
    if (e.allDay) return false;
    const start = Date.parse(e.start);
    return start > nowMs - MIN && start - nowMs <= 5 * MIN;
  });
  if (soon) return { kind: "meeting", label: soon.title };
  if (finished && nowMs - finished.at < FINISH_GLOW_MS) return { kind: "claude", label: `${finished.title} finished` };
  const failing = prs?.prs.find((p) => p.ci === "fail");
  if (failing) return { kind: "ci", label: failing.title };
  if (focusing) return { kind: "focus", label: "Focus" };
  return null;
}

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
  const presenting = usePresenting();
  const finished = useSessionFinished();
  // The clock ticks every 30 s; a fresh finish re-renders through the store, and the next tick after two minutes
  // ends the glow.
  const nowMs = Math.max(useNow(30_000), finished?.at ?? 0);
  const calendar = useProvider<CalendarData>("calendar");
  const prs = useProvider<GithubPrsData>("github_prs");
  // Build 131, deadlines on the timeline: Todoist tasks due at a set time today (date-only ones have no place on it).
  const todoist = useProvider<TodoistData>("todoist");
  const glowOn = glowWanted && !presenting;

  // The live bar never shows sample meetings; the design preview page does.
  const events = calendar.isSample && !location.pathname.includes("__preview") ? [] : calendar.data?.events ?? [];
  let focusing = false;
  if (glowOn) try {
    focusing = readTimers(window.localStorage, nowMs).some((t) => t.label.startsWith("Focus") && (t.endsAt ?? 0) > nowMs);
  } catch {
    /* storage unavailable */
  }
  const glow = glowOn ? pickGlow(events, prs.isSample ? null : prs.data ?? null, focusing, nowMs, finished) : null;

  const now = new Date(nowMs);
  const dayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const dayEnd = dayStart + 24 * HOUR;
  const today = events
    .filter((e) => !e.allDay)
    .map((e) => ({ e, start: Date.parse(e.start), end: Date.parse(e.end) }))
    .filter((x) => Number.isFinite(x.start) && x.end > dayStart && x.start < dayEnd)
    .sort((a, b) => a.start - b.start);
  // 7:00 to midnight, earlier when the day starts earlier.
  const from = Math.min(dayStart + 7 * HOUR, today[0]?.start ?? Infinity, nowMs - HOUR);
  const to = dayEnd;
  // Free stretches from now on, between the events, until 23:00.
  const gaps: [number, number][] = [];
  let cursor = nowMs;
  for (const x of [...today, { start: dayStart + 23 * HOUR, end: dayEnd }]) {
    if (x.start - cursor >= DEEP_WORK) gaps.push([cursor, x.start]);
    cursor = Math.max(cursor, x.end);
  }

  return (
    <>
    {/* The glow on the screen-side edge, the timeline on the inner one: they never overlap (Richard, 2026-12-09). */}
    {glow && (
      <div aria-hidden className="lb-edge pointer-events-none absolute inset-x-0" data-edge={position === "bottom" ? "bottom" : "top"}>
        <div className="lb-edge-glow" data-glow={glow.kind} />
      </div>
    )}
    {timelineOn && (
      <DayTimeline edge={position === "bottom" ? "top" : "bottom"} today={today} gaps={gaps} from={from} to={to} nowMs={nowMs} presenting={presenting} dues={dueMarks(todoist.data?.tasks ?? [], from, to)} />
    )}
    </>
  );
}

type Slot = { e: CalendarEvent; start: number; end: number };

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

function DayTimeline(props: { edge: "top" | "bottom"; today: Slot[]; gaps: [number, number][]; from: number; to: number; nowMs: number; presenting: boolean; dues?: { id: string; at: number; title: string }[] }) {
  const { edge, today, gaps, from, to, nowMs, presenting } = props;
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

  const info = scrub && !presenting ? describe(at, today, nowMs, to) : null;
  const open = () => {
    if (!info?.event || presenting) return;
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
          {ticks.map((t) => (
            <div key={t} className="lb-timeline-tick" data-noon={new Date(t).getHours() === 12 ? "" : undefined} style={{ left: `${pct(t)}%` }}>
              <span>{new Date(t).toLocaleTimeString([], { hour: "numeric" }).replace(/\s?([AP])M/i, (_, m: string) => m.toLowerCase())}</span>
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
          data-clickable={info.event ? "" : undefined}
          data-testid="bar-timeline-card"
          onClick={open}
          onPointerEnter={stay}
          onPointerLeave={leave}
          style={{ left: `clamp(130px, calc(10px + ${scrub.frac} * (100% - 20px)), calc(100% - 130px))` }}
        >
          <div className="lb-timeline-card-time">{timeOf(at)}{scrub.follow ? "" : " · pinned"}</div>
          <div className="lb-timeline-card-title">{info.title}</div>
          <div className="lb-timeline-card-detail">{info.detail}</div>
        </div>
      )}
    </div>
  );
}
