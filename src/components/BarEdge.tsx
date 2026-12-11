// The full bar's inner edge (Richard, 2026-12-09), two quiet layers:
//  * Day timeline: a thin track from the morning to midnight, today's calendar events as rounded segments, a dot for
//    now, notches every three hours, free stretches of 90 min or more faintly lit (room for deep work), the run-up to
//    a meeting within the hour, a live meeting filling as it goes. Hovering grows it, shows the hours and a card for
//    the moment under the cursor (the event, or how long is free); a click opens the event (Richard, 2026-12-10).
//  * Edge glow: one soft colour for the most urgent signal: a meeting about to start (amber, breathing), a failed
//    check on an open pull request (red), a focus session (accent), a Claude session that just finished (green, until a Claude window is in front or the session resumes, 2 min at most). Calm by default: nothing, most of the time.
// The glow sits on the bar's screen-side edge, the timeline on the inner one. Both switch off from the bar's menu
// (« Bar extras ») or Settings › Bar features, and blank their text while presenting.

import { useEffect, useState } from "react";
import { useNow, useProvider, useSettings } from "../lib/hooks";
import { ipc } from "../lib/ipc";
import { readTimers } from "../lib/nowSlot";
import { usePresenting } from "../lib/presenting";
import { FINISH_GLOW_MS, useSessionFinished } from "../lib/sessionsSignal";
import type { CalendarData, CalendarEvent, DockPosition, GithubPrsData } from "../types/lucent";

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
      <DayTimeline edge={position === "bottom" ? "top" : "bottom"} today={today} gaps={gaps} from={from} to={to} nowMs={nowMs} presenting={presenting} />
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

function DayTimeline(props: { edge: "top" | "bottom"; today: Slot[]; gaps: [number, number][]; from: number; to: number; nowMs: number; presenting: boolean }) {
  const { edge, today, gaps, from, to, nowMs, presenting } = props;
  // Click to open, never hover (Richard, 2026-12-10: the mouse crosses the timeline on the way to every app, so a
  // hover card fired on each pass). A pass-through changes nothing; a click pins the card at that time, a second
  // click, Esc or a click elsewhere closes it, and a click on the card opens the event.
  const [pin, setPin] = useState<{ x: number; width: number; left: number } | null>(null);
  useEffect(() => {
    if (!pin) return;
    const close = () => setPin(null);
    const key = (e: KeyboardEvent) => e.key === "Escape" && close();
    const down = (e: PointerEvent) => !(e.target as Element | null)?.closest?.(".lb-timeline, .lb-timeline-card") && close();
    const timer = window.setTimeout(close, 8000);
    window.addEventListener("keydown", key);
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("blur", close);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", key);
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("blur", close);
    };
  }, [pin]);
  const pct = (ms: number) => Math.min(100, Math.max(0, ((ms - from) / (to - from)) * 100));
  // Hour notches every three hours (noon a little stronger).
  const ticks: number[] = [];
  const firstTick = new Date(from);
  firstTick.setMinutes(0, 0, 0);
  for (let t = firstTick.getTime() + HOUR; t < to; t += HOUR) if (new Date(t).getHours() % 3 === 0) ticks.push(t);
  const next = today.find((x) => x.start > nowMs);
  const soon = next && next.start - nowMs <= HOUR ? next : null;

  const at = pin ? from + ((pin.x - pin.left) / pin.width) * (to - from) : 0;
  const info = pin && !presenting ? describe(at, today, nowMs, to) : null;
  const toggle = (e: React.MouseEvent<HTMLDivElement>) => {
    if (presenting) return;
    const r = e.currentTarget.getBoundingClientRect();
    setPin((p) => (p ? null : { x: e.clientX, width: r.width, left: r.left }));
  };
  const open = () => {
    if (!info?.event || presenting) return;
    void ipc.openTarget(info.event.url ?? "calendar-app").catch(() => undefined);
    setPin(null);
  };

  return (
    <div aria-hidden={presenting || undefined} className="lb-edge pointer-events-none absolute inset-x-0" data-edge={edge}>
      <div
        className="lb-timeline pointer-events-auto"
        data-testid="bar-timeline"
        data-pinned={pin ? "" : undefined}
        onClick={toggle}
      >
        <div className="lb-timeline-track">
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
          <div className="lb-timeline-now" style={{ left: `${pct(nowMs)}%` }} />
          {pin && <div className="lb-timeline-cursor" style={{ left: `${((pin.x - pin.left) / pin.width) * 100}%` }} />}
        </div>
      </div>
      {info && pin && (
        <div
          className="lb-timeline-card"
          data-edge={edge}
          data-clickable={info.event ? "" : undefined}
          onClick={open}
          style={{ left: Math.min(Math.max(pin.x - pin.left, 130), pin.width - 130) }}
        >
          <div className="lb-timeline-card-title">{info.title}</div>
          <div className="lb-timeline-card-detail">{info.detail}</div>
        </div>
      )}
    </div>
  );
}
