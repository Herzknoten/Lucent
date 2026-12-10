// The full bar's inner edge (Richard, 2026-12-09), two quiet layers:
//  * Day timeline: a hairline from the morning to midnight, today's calendar events as segments, a tick for now,
//    free stretches of 90 min or more faintly lit (room for deep work). Hover a segment for its title and time.
//  * Edge glow: one soft colour for the most urgent signal: a meeting about to start (amber, breathing), a failed
//    check on an open pull request (red), a focus session (accent), a Claude session that just finished (green, until a Claude window is in front or the session resumes, 2 min at most). Calm by default: nothing, most of the time.
// The glow sits on the bar's screen-side edge, the timeline on the inner one. Both switch off from the bar's menu
// (« Bar extras ») or Settings › Bar features, and blank their text while presenting.

import { useNow, useProvider, useSettings } from "../lib/hooks";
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

  const events = calendar.isSample ? [] : calendar.data?.events ?? [];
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
  const pct = (ms: number) => Math.min(100, Math.max(0, ((ms - from) / (to - from)) * 100));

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
    <div aria-hidden={presenting || undefined} className="lb-edge pointer-events-none absolute inset-x-0" data-edge={position === "bottom" ? "top" : "bottom"}>
      {timelineOn && (
        <div className="lb-timeline" data-testid="bar-timeline">
          <div className="lb-timeline-past" style={{ width: `${pct(nowMs)}%` }} />
          {gaps.map(([a, b]) => (
            <div key={a} className="lb-timeline-gap" style={{ left: `${pct(a)}%`, width: `${pct(b) - pct(a)}%` }} />
          ))}
          {today.map((x) => {
            const live = x.start <= nowMs && nowMs < x.end;
            return (
              <div
                key={`${x.e.uid}:${x.start}`}
                className="lb-timeline-event pointer-events-auto"
                data-live={live ? "" : undefined}
                data-past={x.end <= nowMs ? "" : undefined}
                title={presenting ? undefined : `${x.e.title}, ${timeOf(x.start)} to ${timeOf(x.end)}${x.e.location ? `, ${x.e.location}` : ""}`}
                style={{ left: `${pct(x.start)}%`, width: `max(3px, ${pct(x.end) - pct(x.start)}%)` }}
              />
            );
          })}
          <div className="lb-timeline-now" style={{ left: `${pct(nowMs)}%` }} title={timeOf(nowMs)} />
        </div>
      )}
    </div>
    </>
  );
}
