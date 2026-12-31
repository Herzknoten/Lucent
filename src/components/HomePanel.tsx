// What the centre pill opens into: the time and the weather, what is on right now, the music, a countdown, and the
// day's schedule or tasks. Everything here is one of Herzbar's own tiles in small; nothing is fetched for it.

import { ChevronRight, Pause, Play, SkipBack, SkipForward, Timer, X } from "lucide-react";
import { useState } from "react";
import { formatClock, formatFullDate, formatTime } from "../lib/format";
import { useLocalState, useMedia, useNow, useProvider } from "../lib/hooks";
import { errorMessage, ipc } from "../lib/ipc";
import { setPillTimer, usePillTimer } from "../lib/pillTimer";
import { usePresenting } from "../lib/presenting";
import { openWaiting } from "../lib/sessionsSignal";
import type { NowItem } from "../lib/nowSlot";
import type { TodoistData, TodoistTask, WeatherData } from "../types/lucent";
import { ClockSchedule } from "../widgets/ClockSchedule";
import { MeetingSwitch, PanelRow, QuickAdd, TaskCheck, type useQuickAdd } from "../widgets/NowWidget";
import { weatherIcon } from "../widgets/WeatherWidget";

const MINUTES = [5, 15, 25, 50];
const TASKS = 6;

type Quick = ReturnType<typeof useQuickAdd>;

export function HomePanel(props: { items: NowItem[]; nowMs: number; waiting: readonly string[]; quick: Quick; adding: boolean; onAdded: () => void; close: () => void }) {
  const { items, nowMs, waiting, quick, adding, onAdded, close } = props;
  const presenting = usePresenting();
  const todoist = useProvider<TodoistData>("todoist");
  const hasTasks = !!todoist.data;
  const [picked, setTab] = useLocalState<"day" | "tasks">("lucent.home.tab", "day");
  // Asked for a new task: that is where it shows up.
  const tab = !hasTasks ? "day" : adding ? "tasks" : picked;
  // The schedule below lists the meetings too: up here a call, and the meeting he is about to join (its « Check »).
  const live = items.filter((i) => i.kind === "call" || (i.kind === "meeting" && (tab === "tasks" || ((i.startsInMin ?? 0) > 0 && (i.startsInMin ?? 0) <= 15))));

  return (
    <div className="flex flex-col gap-3">
      <Header />
      {(waiting.length > 0 || live.length > 0) && (
        <div className="flex flex-col gap-0.5">
          {waiting.length > 0 && (
            <button
              className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-xl border-none bg-transparent px-2 py-1.5 text-start"
              data-testid="home-waiting"
              onClick={() => {
                close();
                void openWaiting();
              }}
            >
              <span className="flex w-4 shrink-0 justify-center"><span className="lb-now-dot h-2 w-2" /></span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-[12.5px] font-semibold">{waiting[0]}</span>
                <span className="block text-[11px] lb-muted">{waiting.length > 1 ? `Waits for your answer, and ${waiting.length - 1} more` : "Waits for your answer"}</span>
              </span>
              <ChevronRight size={14} className="shrink-0 lb-muted" />
            </button>
          )}
          {live.map((i) => (
            <PanelRow key={i.key} item={i} nowMs={nowMs} discreet={presenting} />
          ))}
          {!live.some((i) => i.kind === "call") && <MeetingSwitch />}
        </div>
      )}
      <Music />
      <Countdown />
      {hasTasks && (
        <div className="lb-home-tabs flex gap-1 rounded-full p-[3px]" role="tablist">
          {(["day", "tasks"] as const).map((id) => (
            <button key={id} role="tab" aria-selected={tab === id} className="lb-focus lb-press-off h-7 flex-1 rounded-full border-none text-[12px] font-semibold" onClick={() => (adding && onAdded(), setTab(id))}>
              {id === "day" ? "Schedule" : presenting ? "Tasks" : `Tasks ${todoist.data!.total}`}
            </button>
          ))}
        </div>
      )}
      {tab === "day" ? <ClockSchedule listMax="196px" /> : presenting ? <p className="m-0 px-2 py-3 text-[12px] lb-muted">Hidden while you present.</p> : <Tasks data={todoist.data!} quick={quick} adding={adding} onAdded={onAdded} />}
      {/* Asked for a new task while the list is hidden or not there yet: the line alone. */}
      {adding && (tab === "day" || presenting) && <QuickAdd quick={quick} autoFocus onDone={onAdded} onCancel={onAdded} />}
      {quick.error && <div className="px-2 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{quick.error}</div>}
    </div>
  );
}

function Header() {
  const now = new Date(useNow(1000));
  const weather = useProvider<WeatherData>("weather").data;
  const Sky = weather ? weatherIcon(weather.code, weather.isDay) : null;
  return (
    <div className="flex items-end gap-3 px-1">
      <div className="min-w-0 flex-1">
        <div className="text-[38px] font-light leading-none tabular-nums tracking-[-0.02em]">{formatTime(now)}</div>
        <div className="mt-1.5 truncate text-[12.5px] lb-muted first-letter:uppercase">{formatFullDate(now)}</div>
      </div>
      {weather && Sky && weather.current !== null && (
        <div className="flex shrink-0 flex-col items-end" title={weather.city}>
          <span className="flex items-center gap-1.5 text-[17px] font-medium tabular-nums">
            <Sky size={18} />
            {Math.round(weather.current)}°
          </span>
          {weather.high !== null && weather.low !== null && (
            <span className="mt-1 text-[11px] tabular-nums lb-muted">
              {Math.round(weather.high)}° / {Math.round(weather.low)}°
            </span>
          )}
        </div>
      )}
    </div>
  );
}

function Music() {
  const media = useMedia();
  const [error, setError] = useState<string | null>(null);
  if (!media.available || !media.title) return null;
  const playing = media.status === "Playing";
  const run = (what: "toggle" | "next" | "previous") => {
    setError(null);
    ipc.mediaCommand(what).catch((e) => setError(errorMessage(e)));
  };
  return (
    <div className="lb-home-music relative flex items-center gap-3 overflow-hidden rounded-2xl p-2" data-testid="home-music">
      {media.thumbnail && <img aria-hidden src={media.thumbnail} alt="" className="lb-home-wash" draggable={false} />}
      {media.thumbnail && <img src={media.thumbnail} alt="" className="relative h-12 w-12 shrink-0 rounded-[10px] object-cover" draggable={false} />}
      <div className="relative min-w-0 flex-1 ps-1 leading-tight">
        <div className="truncate text-[13px] font-semibold">{media.title}</div>
        <div className="mt-0.5 truncate text-[11.5px] lb-muted">{error ?? media.artist}</div>
      </div>
      <div dir="ltr" className="relative flex shrink-0 items-center gap-1 pe-1">
        <button className="lb-icon-btn lb-focus h-8 w-8" disabled={!media.canPrevious} onClick={() => run("previous")} aria-label="Previous">
          <SkipBack size={14} fill="currentColor" />
        </button>
        <button className="lb-icon-btn lb-focus h-9 w-9 rounded-full" style={{ background: "var(--lb-text)", color: "var(--lb-home-ink)" }} onClick={() => run("toggle")} aria-label={playing ? "Pause" : "Play"}>
          {playing ? <Pause size={15} fill="currentColor" /> : <Play size={15} fill="currentColor" className="translate-x-[1px]" />}
        </button>
        <button className="lb-icon-btn lb-focus h-8 w-8" disabled={!media.canNext} onClick={() => run("next")} aria-label="Next">
          <SkipForward size={14} fill="currentColor" />
        </button>
      </div>
    </div>
  );
}

function Countdown() {
  const timer = usePillTimer();
  const now = useNow(timer ? 1000 : 60_000);
  const left = timer ? Math.max(0, timer.endsAt - now) : 0;
  return (
    <div className="flex h-8 items-center gap-1.5 px-1" data-testid="home-timer">
      <Timer size={15} className="me-1 shrink-0 lb-muted" />
      {timer ? (
        <>
          <span className="w-[52px] shrink-0 text-[13px] font-semibold tabular-nums">{formatClock(left / 1000)}</span>
          <span className="h-1 min-w-0 flex-1 overflow-hidden rounded-full" style={{ background: "var(--lb-track)" }}>
            <span className="block h-full rounded-full" style={{ width: `${(left / (timer.minutes * 60_000)) * 100}%`, background: "var(--lb-accent)" }} />
          </span>
          <button className="lb-icon-btn lb-focus h-7 w-7" onClick={() => setPillTimer(null)} aria-label="Stop the timer" title="Stop the timer">
            <X size={14} />
          </button>
        </>
      ) : (
        MINUTES.map((m) => (
          <button key={m} className="lb-focus h-7 flex-1 rounded-full border-none text-[12px] tabular-nums" style={{ background: "var(--lb-track)", color: "var(--lb-text)" }} onClick={() => setPillTimer(m)}>
            {m} min
          </button>
        ))
      )}
    </div>
  );
}

function Tasks({ data, quick, adding, onAdded }: { data: TodoistData; quick: Quick; adding: boolean; onAdded: () => void }) {
  const [done, setDone] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const tasks = data.tasks.filter((t) => !done.has(t.id));
  const back = (id: string) => setDone((d) => new Set([...d].filter((x) => x !== id)));
  const complete = (t: TodoistTask) => {
    setDone((d) => new Set(d).add(t.id));
    setError(null);
    ipc.todoistClose(t.id).catch((e) => {
      back(t.id);
      setError(errorMessage(e));
    });
  };
  const more = Math.max(0, data.total - (data.tasks.length - tasks.length) - Math.min(TASKS, tasks.length));
  return (
    <div className="flex flex-col gap-0.5" data-testid="home-tasks">
      {tasks.length === 0 && <p className="m-0 px-2 py-2 text-[12px] lb-muted">Nothing due.</p>}
      {tasks.slice(0, TASKS).map((t) => (
        <div key={t.id} className="lb-row flex items-center gap-2.5 rounded-lg px-2 py-1.5">
          <TaskCheck task={t} ticking={false} onComplete={() => complete(t)} />
          <button className="min-w-0 flex-1 truncate border-none bg-transparent p-0 text-start text-[12.5px]" title={t.content} onClick={() => void ipc.openTarget(t.url)}>
            {t.content}
          </button>
          {t.overdue && <span className="shrink-0 text-[11px]" style={{ color: "var(--lb-red)" }}>Overdue</span>}
        </div>
      ))}
      {more > 0 && (
        <button className="lb-ghost lb-focus self-start px-2 text-[11.5px]" onClick={() => void ipc.openTarget("todoist-app")}>
          {more} more in Todoist
        </button>
      )}
      <div className="mt-1.5">
        <QuickAdd quick={quick} autoFocus={adding} onDone={onAdded} />
      </div>
      {error && <div className="px-2 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
    </div>
  );
}
