// The Now slot: one capsule, the most urgent of the next meeting, a running timer, the top Todoist task and the music
// (ranking in lib/nowSlot.ts). Click: everything waiting, with Todoist tick-off and quick add. Middle-click: straight
// to quick add.

import { BellOff, CalendarClock, Check, Mic, MicOff, Music, Phone, Sparkles, Timer, Video, VideoOff, ScreenShare, PhoneOff } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { toggleCallMute, toggleZoom, useCallState } from "../lib/calls";
import { setMeeting, useMeeting } from "../lib/meeting";
import { usePresenting } from "../lib/presenting";
import { errorMessage, ipc, subscribe, type AvMixerState } from "../lib/ipc";
import { useMedia, useNow, usePreview, useProvider, useSettings } from "../lib/hooks";
import { clockText, joinLink, meetingApp, minutesText, rankNow, readTimers, type NowItem } from "../lib/nowSlot";
import { useSyncProgress } from "../lib/syncProgress";
import type { CalendarData, TodoistData, TodoistTask, WidgetProps } from "../types/lucent";

const TODOIST_RED = "#E44332";
const PRIORITY = ["", "var(--lb-muted-fg, #8a8a8a)", "#246FE0", "#EB8909", "#D1453B"];

function readStoredTimers(nowMs: number) {
  try {
    return readTimers(window.localStorage, nowMs);
  } catch {
    return [];
  }
}

export function NowWidget({ span }: WidgetProps) {
  const preview = usePreview();
  // Perf: a 1 s tick only while the capsule shows a countdown; otherwise every 15 s (minute texts; a timer started
  // in another tile shows within 15 s).
  const [fast, setFast] = useState(false);
  const nowMs = useNow(fast ? 1000 : 15_000);
  const calendar = useProvider<CalendarData>("calendar");
  const todoist = useProvider<TodoistData>("todoist");
  const media = useMedia();
  const rawCall = useCallState();
  const meeting = useMeeting();
  const sync = useSyncProgress(!preview);
  // Richard, 2026-12-13: « tasks should not be part of the now widget, focus on what's now ». Tasks live in the Tasks
  // tile only; Now keeps the quick-add box (Win+Alt+T, middle-click, dropped text), nothing else of Todoist.
  // Meeting mode also covers Granola alone (in person), a manual « on », and the 30 s after hanging up: the capsule
  // shows it as the call it stands for.
  const call = useMemo(
    () =>
      meeting?.on && !rawCall?.active
        ? { camera: false, recording: false, muted: false, ...rawCall, active: true, app: meeting.app ?? "Meeting", sinceMs: meeting.sinceMs }
        : rawCall,
    [rawCall, meeting],
  );
  const cardRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [open, setOpen] = useState(false);
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [ticking, setTicking] = useState<string | null>(null);

  const timers = useMemo(() => readStoredTimers(nowMs), [nowMs]);
  const items = useMemo(
    () => rankNow({ events: calendar.data?.events ?? null, tasks: [], taskTotal: 0, media: null, timers, call, sync: null }, nowMs),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [calendar.data, todoist.data, done, media.title, media.status, media.available, timers, nowMs, call, sync],
  );
  const top = items[0];
  // The 1 s tick only while the capsule itself counts down (a timer outranked by a meeting needs none).
  useEffect(() => setFast(top.kind === "timer"), [top.kind]);

  useEffect(() => {
    if (open && adding) requestAnimationFrame(() => inputRef.current?.focus());
  }, [open, adding]);

  const complete = (task: TodoistTask) => {
    setTicking(task.id);
    setError(null);
    // A short tick first, then the next task slides in.
    window.setTimeout(() => {
      setDone((d) => new Set(d).add(task.id));
      setTicking(null);
    }, 380);
    ipc
      .todoistClose(task.id)
      .then((r) => {
        if (r?.status !== "simulated")
          setDone((d) => {
            const n = new Set(d);
            n.delete(task.id);
            return n;
          });
      })
      .catch((e) => {
        setDone((d) => {
          const n = new Set(d);
          n.delete(task.id);
          return n;
        });
        setError(errorMessage(e));
      });
  };

  const add = () => {
    const text = draft.trim();
    if (!text || busy) return;
    setBusy(true);
    setError(null);
    ipc
      .todoistQuickAdd(text)
      .then(() => {
        setDraft("");
        setAdding(false);
      })
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setBusy(false));
  };

  const openQuickAdd = () => {
    setAdding(true);
    setOpen(true);
  };

  // Win+Alt+T (or Ctrl+Alt+Shift+T) from anywhere: the backend focuses the dock, this opens quick add.
  useEffect(() => {
    if (preview) return;
    return subscribe("now:quick-add", () => {
      setPeek(false);
      setAdding(true);
      setOpen(true);
    });
  }, [preview]);

  // Hover peek (the Now slot plan): resting on the capsule lists what waits underneath; leaving closes it unless
  // the pointer went into the list. A click keeps it open as before.
  const [peek, setPeek] = useState(false);
  const peekTimer = useRef(0);
  useEffect(() => () => window.clearTimeout(peekTimer.current), []);
  const peekIn = () => {
    if (preview || open) return;
    window.clearTimeout(peekTimer.current);
    peekTimer.current = window.setTimeout(() => setPeek(true), 450);
  };
  const peekOut = () => {
    window.clearTimeout(peekTimer.current);
    if (!open) peekTimer.current = window.setTimeout(() => setPeek(false), 300);
  };
  const peekHold = () => window.clearTimeout(peekTimer.current);

  return (
    <>
      <WidgetCard
        span={span}
        cardRef={cardRef}
        hug
        title={open || peek ? undefined : tooltip(top, nowMs)}
        onClick={() => {
          if (preview) return;
          window.clearTimeout(peekTimer.current);
          // Peeking: the click pins it open; otherwise it toggles.
          if (peek) setPeek(false), setOpen(true);
          else setOpen((o) => !o);
        }}
        className="lb-now cursor-pointer"
      >
        <div
          className="lb-now-body flex h-full min-w-0 items-center gap-2"
          data-kind={top.kind}
          data-urgent={top.kind === "meeting" && (top.startsInMin ?? 99) <= 5 ? "" : undefined}
          key={top.key}
          onMouseEnter={peekIn}
          onMouseLeave={peekOut}
          onAuxClick={(e) => {
            if (e.button === 1 && !preview) {
              e.preventDefault();
              openQuickAdd();
            }
          }}
          onMouseDown={(e) => e.button === 1 && e.preventDefault()}
        >
          <BarFace item={top} nowMs={nowMs} media={media} ticking={ticking} onComplete={preview ? undefined : complete} narrow={span === "1x1"} />
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open || peek} onClose={() => (setOpen(false), setPeek(false), setAdding(false))} width={340} testId="now-flyout">
        <div
          className="flex flex-col gap-1"
          onMouseEnter={peekHold}
          onMouseLeave={peekOut}
          // A click inside pins a peeked panel open: using it must never close it.
          onClickCapture={() => {
            window.clearTimeout(peekTimer.current);
            if (peek) setPeek(false), setOpen(true);
          }}
        >
          {items
            .filter((it) => it.kind === "call" || it.kind === "meeting" || it.kind === "later" || it.kind === "timer" || it.kind === "sync")
            .map((it) => (
              <PanelRow key={it.key} item={it} nowMs={nowMs} />
            ))}
          {/* Build 137 (Richard: « restricted to meetings and scheduled events »): what plays and what syncs stay in
              their own tiles, never here. */}
          {/* Meeting mode one click away even with no call (Richard, 2026-12-13: it was hidden in Bar extras). */}
          {!preview && !items.some((it) => it.kind === "call") && <MeetingSwitch />}
          {adding && (
            <form
              className="flex items-center gap-1.5 px-1.5"
              onSubmit={(e) => {
                e.preventDefault();
                add();
              }}
            >
              <input
                ref={inputRef}
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => e.key === "Escape" && (e.stopPropagation(), setAdding(false))}
                placeholder="Pset 4 fri 5pm #School p2"
                disabled={busy}
                className="lb-focus h-7 min-w-0 flex-1 rounded-[6px] border-none px-2 text-[12.5px]"
                style={{ background: "var(--lb-track)", color: "var(--lb-text)" }}
                aria-label="New Todoist task"
              />
              <button type="submit" disabled={busy || !draft.trim()} className="lb-focus rounded-full border-none px-2.5 py-1 text-[12px] font-semibold" style={{ background: TODOIST_RED, color: "#fff", opacity: busy || !draft.trim() ? 0.5 : 1 }}>
                Add
              </button>
            </form>
          )}
          {error && <div className="px-2 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
        </div>
      </Popover>
    </>
  );
}

function TaskCheck(props: { task: TodoistTask; ticking: boolean; onComplete?: () => void }) {
  return (
    <button
      aria-label={`Complete ${props.task.content}`}
      className="lb-now-check lb-keep-size lb-focus flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full border-[1.5px] p-0"
      data-ticking={props.ticking ? "" : undefined}
      style={{ borderColor: PRIORITY[props.task.priority] ?? PRIORITY[1], background: props.ticking ? PRIORITY[props.task.priority] ?? PRIORITY[1] : "transparent" }}
      onClick={(e) => {
        e.stopPropagation();
        props.onComplete?.();
      }}
    >
      {props.ticking && <Check size={11} strokeWidth={3} color="#fff" />}
    </button>
  );
}

function BarFace(props: { item: NowItem; nowMs: number; media: ReturnType<typeof useMedia>; ticking: string | null; onComplete?: (t: TodoistTask) => void; narrow?: boolean }) {
  const { item, nowMs } = props;
  const line = (icon: React.ReactNode, value: React.ReactNode, extra?: React.ReactNode) => (
    <>
      <span className="lb-keep-size flex h-5 w-5 shrink-0 items-center justify-center">{icon}</span>
      {/* Build 130: the size counts. 1x1 keeps the text short (the rest is in the tooltip and the panel). */}
      <span className={`min-w-0 truncate text-[12px] font-semibold ${props.narrow ? "max-w-[110px]" : "max-w-[260px]"}`}>{value}</span>
      {extra}
    </>
  );
  switch (item.kind) {
    case "call":
      return line(<MuteButton muted={item.call?.zoomMuted ?? !!item.call?.muted} zoom={item.call?.app === "Zoom"} />, <CallText item={item} />, <CallMarks item={item} />);
    case "meeting": {
      const e = item.event!;
      const live = (item.startsInMin ?? 0) <= 0;
      // Build 138 (Richard: « just icon plus time for incoming », the name shows on click): no title on the bar.
      // Join appears from 5 minutes before the start.
      return line(
        <MeetingIcon event={e} />,
        <span className="tabular-nums">{live ? `${minutesText(item.endsInMin ?? 0)} left` : `in ${minutesText(item.startsInMin ?? 0)}`}</span>,
        joinLink(e) && (item.startsInMin ?? 0) <= 5 ? (
          <button
            className="lb-now-join lb-focus shrink-0 rounded-full border-none px-2 py-0.5 text-[11px] font-semibold"
            data-testid="now-join"
            title="Join: opens the meeting app directly when it is Zoom"
            onClick={(ev) => {
              ev.stopPropagation();
              void ipc.joinMeeting(joinLink(e)!);
            }}
          >
            <Video size={12} className="mr-1 inline" />
            Join
          </button>
        ) : undefined,
      );
    }
    case "timer": {
      const t = item.timer!;
      const left = t.endsAt !== null ? t.endsAt - nowMs : null;
      const ring = t.totalMs && left !== null ? Math.min(1, Math.max(0, 1 - left / t.totalMs)) : null;
      return line(
        ring !== null ? <ProgressRing value={ring} /> : <Timer size={17} />,
        <>
          <span className="tabular-nums">{left !== null ? clockText(left) : clockText(nowMs - (t.startedAt ?? nowMs))}</span>
          <span className="lb-muted font-normal"> · {t.label}</span>
        </>,
      );
    }
    case "sync": {
      const s = item.sync!;
      return line(
        <ProgressRing value={s.pct / 100} />,
        <>
          Syncing {s.label}
          <span className="lb-muted font-normal tabular-nums"> · {Math.round(s.pct)}%</span>
        </>,
      );
    }
    case "task": {
      const task = item.task!;
      const more = (item.taskCount ?? 1) - 1;
      return line(
        <TaskCheck task={task} ticking={props.ticking === task.id} onComplete={props.onComplete ? () => props.onComplete!(task) : undefined} />,
        <>
          {task.content}
          {more > 0 && <span className="lb-muted font-normal"> · +{more}</span>}
        </>,
        task.overdue ? <span className="lb-now-dot shrink-0" aria-label="overdue" /> : undefined,
      );
    }
    case "media":
      return line(
        <Music size={17} />,
        <>
          {props.media.title}
          {props.media.artist && <span className="lb-muted font-normal"> · {props.media.artist}</span>}
        </>,
      );
    case "later":
      return line(<MeetingIcon event={item.event!} muted />, <span className="font-normal tabular-nums">{timeOf(item.event!.start)}</span>);
    default:
      return line(<Sparkles size={16} className="lb-muted" />, <span className="font-normal lb-muted">All clear</span>);
  }
}

/** The event's icon: Zoom's or Google Meet's when its link is one of theirs, else the calendar. Drawn here, no image. */
function MeetingIcon({ event, muted }: { event: Parameters<typeof meetingApp>[0]; muted?: boolean }) {
  const app = meetingApp(event);
  if (app === "zoom") {
    return (
      <svg width={18} height={18} viewBox="0 0 24 24" aria-label="Zoom" data-testid="now-icon-zoom">
        <rect width="24" height="24" rx="6.5" fill="#0B5CFF" />
        <rect x="5" y="8" width="9.5" height="8" rx="2.2" fill="#fff" />
        <path d="M15.5 11.2 19 8.8v6.4l-3.5-2.4z" fill="#fff" />
      </svg>
    );
  }
  if (app === "meet") {
    return (
      <svg width={18} height={18} viewBox="0 0 24 24" aria-label="Google Meet" data-testid="now-icon-meet">
        <path d="M3 8.5 7 5v3.5z" fill="#EA4335" />
        <path d="M7 5h8a1.5 1.5 0 0 1 1.5 1.5V10L14 12V8.5H7z" fill="#FBBC04" />
        <path d="M3 8.5h4v7H3z" fill="#4285F4" />
        <path d="M3 15.5h4V19H4.5A1.5 1.5 0 0 1 3 17.5z" fill="#1967D2" />
        <path d="M7 15.5h7V12l2.5 2v3.5A1.5 1.5 0 0 1 15 19H7z" fill="#34A853" />
        <path d="M14 12l5.6-4.6a.6.6 0 0 1 1 .5v8.2a.6.6 0 0 1-1 .5z" fill="#00AC47" />
      </svg>
    );
  }
  return app === "teams" ? <Video size={17} className={muted ? "lb-muted" : undefined} /> : <CalendarClock size={17} className={muted ? "lb-muted" : undefined} />;
}

function MuteButton({ muted, zoom }: { muted: boolean; zoom?: boolean }) {
  const [busy, setBusy] = useState(false);
  const where = zoom ? "Zoom" : "Windows";
  return (
    <button
      className="lb-now-mute lb-keep-size lb-focus flex h-5 w-5 items-center justify-center rounded-full border-none p-0"
      data-muted={muted ? "" : undefined}
      data-testid="now-mute"
      aria-label={muted ? "Unmute the microphone" : "Mute the microphone"}
      title={muted ? `Muted in ${where}. Click to unmute.` : `Click to mute in ${where}`}
      aria-busy={busy}
      onClick={(e) => {
        e.stopPropagation();
        // Not `disabled` while busy: a disabled element under the cursor makes the panel see the mouse leave, which
        // closed it (Richard, 2026-12-13: « it was only to mute the mic not close the panel »).
        if (busy) return;
        setBusy(true);
        toggleCallMute()
          .catch(() => undefined)
          .finally(() => setBusy(false));
      }}
    >
      {muted ? <MicOff size={14} /> : <Mic size={14} />}
    </button>
  );
}

function CallText({ item }: { item: NowItem }) {
  // While private (presenting, or automatically during the call) the meeting title stays hidden; the app shows.
  const presenting = usePresenting();
  const name = (!presenting && item.event?.title) || item.call?.app || "Call";
  return (
    <>
      {name}
      <span className="lb-muted font-normal"> · {(item.callMin ?? 0) < 1 ? "just joined" : minutesText(item.callMin ?? 0)}</span>
      {item.overMin !== undefined && item.overMin >= 1 && (
        <span className="font-semibold" style={{ color: "var(--lb-amber)" }}>
          {" "}
          · over by {minutesText(item.overMin)}
        </span>
      )}
    </>
  );
}

function CallMarks({ item }: { item: NowItem }) {
  return (
    <>
      {item.call?.zoomVideo != null ? (
        <VideoButton on={item.call.zoomVideo} />
      ) : (
        item.call?.camera && <Video size={14} className="shrink-0 lb-muted" aria-label="Camera on" />
      )}
      {item.call?.recording && <span className="lb-now-rec shrink-0" title="Granola is recording" aria-label="Recording" />}
      <QuietMark />
    </>
  );
}

/** Zoom's Share (opens Zoom's picker) and Leave (Zoom asks to confirm), in the panel only (build 130). */
function ZoomPress({ what }: { what: "share" | "leave" }) {
  const [failed, setFailed] = useState(false);
  const leave = what === "leave";
  return (
    <button
      className="lb-now-mute lb-keep-size lb-focus flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-none p-0"
      data-muted={leave || failed ? "" : undefined}
      data-testid={`now-zoom-${what}`}
      aria-label={leave ? "Leave the meeting" : "Share screen"}
      title={failed ? "Zoom's button was not found" : leave ? "Leave the meeting (Zoom asks to confirm)" : "Share screen (opens Zoom's picker)"}
      onClick={(e) => {
        e.stopPropagation();
        setFailed(false);
        toggleZoom(what).catch(() => setFailed(true));
      }}
    >
      {leave ? <PhoneOff size={13} /> : <ScreenShare size={13} />}
    </button>
  );
}

/** Zoom's Start/Stop Video, pressed for him (build 118). */
function VideoButton({ on }: { on: boolean }) {
  const [busy, setBusy] = useState(false);
  return (
    <button
      className="lb-now-mute lb-keep-size lb-focus flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-none p-0"
      data-muted={on ? undefined : ""}
      data-testid="now-video"
      aria-label={on ? "Stop video" : "Start video"}
      title={on ? "Camera on in Zoom. Click to stop video." : "Camera off in Zoom. Click to start video."}
      aria-busy={busy}
      onClick={(e) => {
        e.stopPropagation();
        if (busy) return;
        setBusy(true);
        toggleZoom("video")
          .catch(() => undefined)
          .finally(() => setBusy(false));
      }}
    >
      {on ? <Video size={13} /> : <VideoOff size={13} />}
    </button>
  );
}

function QuietMark() {
  const meeting = useMeeting();
  if (!meeting?.on) return null;
  return <BellOff size={13} className="shrink-0 lb-muted" data-testid="meeting-quiet" aria-label="Meeting mode: notifications held" />;
}

/** The override, under the call row: off for this meeting, back on, or back to automatic. */
function MeetingSwitch() {
  const meeting = useMeeting();
  if (!meeting) return null;
  const label = meeting.on ? "Meeting mode on: notifications held" : meeting.detected ? "Meeting mode off for this meeting" : "Meeting mode off";
  return (
    <div className="flex items-center gap-2 px-2 pb-1 text-[11px] lb-muted" data-testid="meeting-switch">
      <BellOff size={13} className="shrink-0" style={{ opacity: meeting.on ? 1 : 0.4 }} />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {meeting.manual !== null && (
        <button className="lb-ghost lb-focus" onClick={() => setMeeting(null)}>
          Automatic
        </button>
      )}
      <button className="lb-ghost lb-focus" data-tone="accent" onClick={() => setMeeting(!meeting.on)}>
        {meeting.on ? "Turn off" : "Turn on"}
      </button>
    </div>
  );
}

function PanelRow({ item, nowMs }: { item: NowItem; nowMs: number }) {
  if (item.kind === "call") {
    return (
      <>
      <div className="lb-row flex items-center gap-2.5 rounded-lg px-2 py-1.5">
        <Phone size={16} className="shrink-0 lb-muted" />
        <div className="min-w-0 flex-1">
          <div className="truncate text-[12.5px] font-semibold">
            <CallText item={item} />
          </div>
          <div className="truncate text-[11px] lb-muted">
            {item.call?.app ?? "Call"}
            {item.call?.camera ? " · camera on" : ""}
            {item.call?.recording ? " · Granola recording" : ""}
            {(item.call?.zoomMuted ?? item.call?.muted) ? " · muted" : ""}
          </div>
        </div>
        {item.call?.app === "Zoom" && <ZoomPress what="share" />}
        {item.call?.zoomVideo != null && <VideoButton on={item.call.zoomVideo} />}
        <MuteButton muted={item.call?.zoomMuted ?? !!item.call?.muted} zoom={item.call?.app === "Zoom"} />
        {item.call?.app === "Zoom" && <ZoomPress what="leave" />}
      </div>
      <MeetingSwitch />
      </>
    );
  }
  if (item.kind === "sync") {
    const s = item.sync!;
    return (
      <div className="lb-row flex items-center gap-2.5 rounded-lg px-2 py-1.5" data-testid="now-sync">
        <ProgressRing value={s.pct / 100} />
        <span className="min-w-0 flex-1 truncate text-[12.5px]">Syncing {s.label}</span>
        <span className="text-[12.5px] font-semibold tabular-nums">{Math.round(s.pct)}%</span>
      </div>
    );
  }
  if (item.kind === "timer") {
    const t = item.timer!;
    const left = t.endsAt !== null ? t.endsAt - nowMs : null;
    return (
      <div className="lb-row flex items-center gap-2.5 rounded-lg px-2 py-1.5">
        <Timer size={16} className="shrink-0 lb-muted" />
        <span className="flex-1 text-[12.5px]">{t.label}</span>
        <span className="text-[12.5px] font-semibold tabular-nums">{left !== null ? clockText(left) : clockText(nowMs - (t.startedAt ?? nowMs))}</span>
      </div>
    );
  }
  const live = (item.startsInMin ?? 0) <= 0;
  return <MeetingRow item={item} live={live} />;
}

/** Build 153 (Richard picked the pre-meeting check, 2026-12-14): from 15 minutes before a meeting its row offers
 *  « Check »: the camera picture and which microphone and speakers the call will use, before he joins. */
const CHECK_FROM_MIN = 15;

function PreCheck() {
  const video = useRef<HTMLVideoElement | null>(null);
  const settings = useSettings();
  const [mixer, setMixer] = useState<AvMixerState | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    let stream: MediaStream | null = null;
    void ipc.avMixerState().then((m) => !stopped && setMixer(m)).catch(() => undefined);
    const md = navigator.mediaDevices;
    if (!md?.getUserMedia) {
      setError("No camera found");
    } else {
      let remembered = "";
      try {
        remembered = localStorage.getItem("lucent.camera.id") ?? "";
      } catch {
        remembered = "";
      }
      const open = (deviceId: string): Promise<MediaStream> =>
        md.getUserMedia({ video: { ...(deviceId ? { deviceId: { exact: deviceId } } : {}), width: { ideal: 480 }, height: { ideal: 270 } } }).catch((err) => {
          // The remembered camera is unplugged: whatever Windows gives first.
          if (deviceId && err?.name === "OverconstrainedError") return open("");
          throw err;
        });
      open(remembered)
        .then((s) => {
          if (stopped) return s.getTracks().forEach((tr) => tr.stop());
          stream = s;
          if (video.current) video.current.srcObject = s;
        })
        .catch((err) => !stopped && setError(err?.name === "NotFoundError" ? "No camera found" : err?.name === "NotReadableError" ? "Another app is using the camera" : errorMessage(err)));
    }
    return () => {
      stopped = true;
      stream?.getTracks().forEach((tr) => tr.stop());
    };
  }, []);
  // What the call will use: the call devices from Settings when set and connected, else Windows' defaults.
  const pick = (list: AvMixerState["inputs"] | undefined, wanted: string | undefined) => {
    const all = list ?? [];
    const chosen = wanted ? all.find((d) => d.id === wanted) : undefined;
    return { name: (chosen ?? all.find((d) => d.isDefault))?.name ?? "none", switched: !!chosen && !chosen.isDefault };
  };
  const mic = pick(mixer?.inputs, settings?.callInput);
  const out = pick(mixer?.outputs, settings?.callOutput);
  return (
    <div className="mx-2 mb-1.5 flex gap-2.5 rounded-lg p-2" style={{ background: "var(--lb-track)" }} data-testid="now-precheck">
      <div className="relative aspect-video w-[150px] shrink-0 overflow-hidden rounded-md" style={{ background: "#000" }}>
        <video ref={video} autoPlay muted playsInline className="h-full w-full object-cover" style={{ transform: "scaleX(-1)" }} />
        {error && <div className="absolute inset-0 flex items-center justify-center p-2 text-center text-[10.5px] lb-muted">{error}</div>}
      </div>
      <div className="min-w-0 flex-1 text-[11px] leading-snug">
        <div className="lb-muted">Microphone</div>
        <div className="truncate font-semibold" title={mic.name}>{mic.name}</div>
        <div className="lb-muted">{mixer ? (mixer.inputMuted ? "Muted in Windows" : `Level ${mixer.inputVolume}%`) : ""}{mic.switched ? " · switches when the call starts" : ""}</div>
        <div className="mt-1 lb-muted">Speakers</div>
        <div className="truncate font-semibold" title={out.name}>{out.name}</div>
        {out.switched && <div className="lb-muted">Switches when the call starts</div>}
      </div>
    </div>
  );
}

function MeetingRow({ item, live }: { item: NowItem; live: boolean }) {
  const e = item.event!;
  const [check, setCheck] = useState(false);
  const canCheck = !live && (item.startsInMin ?? 99) <= CHECK_FROM_MIN;
  return (
    <>
    <div className="lb-row flex items-center gap-2.5 rounded-lg px-2 py-1.5">
      <CalendarClock size={16} className="shrink-0 lb-muted" />
      <div className="min-w-0 flex-1">
        <div className="truncate text-[12.5px] font-semibold">{e.title}</div>
        <div className="truncate text-[11px] lb-muted">
          {timeOf(e.start)} to {timeOf(e.end)} · {live ? `${minutesText(item.endsInMin ?? 0)} left` : `in ${minutesText(item.startsInMin ?? 0)}`}
          {e.location ? ` · ${e.location}` : ""}
        </div>
      </div>
      {canCheck && (
        <button
          className="lb-focus shrink-0 rounded-md border-none px-2 py-1 text-[11.5px] font-semibold"
          style={{ background: check ? "var(--lb-accent)" : "var(--lb-track)", color: check ? "#fff" : "inherit" }}
          aria-pressed={check}
          data-testid="now-check"
          title="Check your camera, microphone and speakers before the meeting"
          onClick={() => setCheck((c) => !c)}
        >
          Check
        </button>
      )}
      {joinLink(e) && (
        <button className="lb-now-join lb-focus shrink-0 rounded-full border-none px-2.5 py-1 text-[11.5px] font-semibold" onClick={() => void ipc.joinMeeting(joinLink(e)!)}>
          Join
        </button>
      )}
    </div>
    {check && canCheck && <PreCheck />}
    </>
  );
}

function ProgressRing({ value }: { value: number }) {
  const r = 7;
  const c = 2 * Math.PI * r;
  return (
    <svg width={18} height={18} viewBox="0 0 18 18" aria-hidden>
      <circle cx={9} cy={9} r={r} fill="none" stroke="currentColor" strokeOpacity={0.22} strokeWidth={2} />
      <circle cx={9} cy={9} r={r} fill="none" stroke="var(--lb-accent)" strokeWidth={2} strokeLinecap="round" strokeDasharray={`${c * value} ${c}`} transform="rotate(-90 9 9)" />
    </svg>
  );
}

function timeOf(iso: string): string {
  return new Date(iso).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

function tooltip(item: NowItem, nowMs: number): string {
  switch (item.kind) {
    case "call":
      return `On a call${item.call?.app ? ` (${item.call.app})` : ""} for ${minutesText(item.callMin ?? 0)}${item.call?.muted ? ", muted" : ""}${item.call?.recording ? ", Granola recording" : ""}`;
    case "meeting":
      return `${item.event!.title}, ${(item.startsInMin ?? 0) <= 0 ? "under way" : `starts in ${minutesText(item.startsInMin ?? 0)}`}`;
    case "timer":
      return `${item.timer!.label}${item.timer!.endsAt ? `, ${clockText(item.timer!.endsAt - nowMs)} left` : ""}`;
    case "task":
      return `Next task: ${item.task!.content}. Click the circle to complete it; middle-click to add a task.`;
    case "later":
      return `Next: ${item.event!.title} at ${timeOf(item.event!.start)}`;
    case "sync":
      return `Syncthing: ${item.sync!.label} syncing, ${Math.round(item.sync!.pct)}% done`;
    default:
      return "Nothing needs you right now. Middle-click to add a task.";
  }
}
