// The middle of the « Islands » bar style: one pill with the thing that matters right now, which grows into a panel with
// the day. It takes the Now tile's place and keeps its rules (Richard, 2026-12-13): what plays or syncs has its own
// tile, so music only shows here when the bar has no music tile; tasks are in the panel, never on the pill.

import { CalendarDays, Music } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useMedia, usePreview, useProvider, useSettings } from "../lib/hooks";
import { ipc, isExtraDock, subscribe } from "../lib/ipc";
import { usePresenting } from "../lib/presenting";
import { noteSessions, useSessionsWaiting } from "../lib/sessionsSignal";
import type { NowItem } from "../lib/nowSlot";
import type { CalendarData, ClaudeSessionsData } from "../types/lucent";
import type { Size } from "../lib/barFit";
import { remoteOld } from "../widgets/ClaudeSessionsWidget";
import { BarFace, useNowItems, useQuickAdd } from "../widgets/NowWidget";
import { HomePanel } from "./HomePanel";
import { Popover, WidgetCard } from "./ui";

/** Minutes before a meeting from which it stands above a waiting session. */
const SOON = 10;

/** `sessions`: who reports the sessions that wait: their tile; the pill itself when the bar is too full for that tile; or
 *  nobody, when the tile is not on this bar (the last report would never change). */
export function CentrePill({ span, hasMusicTile, sessions }: { span: Size; hasMusicTile: boolean; sessions: "tile" | "aside" | "off" }) {
  const preview = usePreview();
  const settings = useSettings();
  const presenting = usePresenting();
  const { items, nowMs } = useNowItems(preview);
  const media = useMedia();
  const calendar = useProvider<CalendarData>("calendar");
  // The same signal as the edge glow, with the same switch.
  const titles = useSessionsWaiting();
  const waiting = sessions !== "off" && settings?.edgeGlow !== false && !presenting ? titles : [];
  const card = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [adding, setAdding] = useState(false);
  const quick = useQuickAdd();
  const top = items[0];

  // Win+Alt+T from anywhere: the backend focuses the bar, this opens quick add.
  useEffect(() => {
    // Every bar hears it; only the main one was given the keyboard.
    if (isExtraDock) return;
    return subscribe("now:quick-add", () => {
      setAdding(true);
      setOpen(true);
    });
  }, []);

  useEffect(() => {
    if (sessions !== "aside" || preview) return;
    const note = (d: ClaudeSessionsData) => noteSessions(d.sessions, Date.now(), !!remoteOld(d, Date.now()));
    const ask = () => void ipc.claudeSessions().then(note).catch(() => undefined);
    ask();
    const off = subscribe("claude:sessions", note);
    const timer = window.setInterval(ask, 60_000);
    return () => {
      off();
      window.clearInterval(timer);
    };
  }, [sessions, preview]);

  const urgent = top.kind === "call" || top.kind === "timer" || (top.kind === "meeting" && (top.startsInMin ?? 99) <= SOON);
  const playing = !hasMusicTile && media.available && media.status === "Playing" && !!media.title;
  const shows = urgent ? "now" : waiting.length > 0 ? "waiting" : top.kind === "meeting" ? "now" : playing ? "music" : "day";
  const narrow = span === "1x1";

  return (
    <>
      <WidgetCard
        span={span}
        cardRef={card}
        title={open ? undefined : "Your day"}
        onClick={() => {
          setAdding(false);
          setOpen((o) => !o);
        }}
        className="lb-now lb-cpill cursor-pointer"
      >
        <div
          key={shows === "now" ? top.key : shows}
          className="lb-now-body flex h-full w-full min-w-0 items-center justify-center gap-2"
          data-kind={shows === "now" ? top.kind : shows}
          data-waiting={waiting.length > 0 ? "" : undefined}
          data-testid="centre-pill"
          onMouseDown={(e) => e.button === 1 && e.preventDefault()}
          onAuxClick={(e) => {
            if (e.button !== 1) return;
            e.preventDefault();
            setAdding(true);
            setOpen(true);
          }}
        >
          {shows === "now" ? (
            <BarFace item={top} nowMs={nowMs} narrow={narrow} tight={narrow} />
          ) : shows === "waiting" ? (
            <Face icon={<span className="lb-now-dot h-2 w-2" />}>{waiting.length > 1 ? `${waiting.length} waiting${narrow ? "" : " for you"}` : narrow ? "Needs you" : "Claude needs you"}</Face>
          ) : shows === "music" ? (
            <Face icon={media.thumbnail ? <img src={media.thumbnail} alt="" className="h-5 w-5 rounded-full object-cover" draggable={false} /> : <Music size={16} />}>{media.title}</Face>
          ) : (
            <Face icon={<CalendarDays size={16} className="lb-muted" />}>{dayText(items, nowMs, !!calendar.data && !calendar.isSample, narrow)}</Face>
          )}
        </div>
      </WidgetCard>
      <Popover anchor={card} open={open} onClose={() => (setOpen(false), setAdding(false))} width={392} testId="home-panel" morph>
        <HomePanel items={items} nowMs={nowMs} waiting={waiting} quick={quick} adding={adding} onAdded={() => setAdding(false)} close={() => setOpen(false)} />
      </Popover>
    </>
  );
}

function Face({ icon, children }: { icon: React.ReactNode; children: React.ReactNode }) {
  return (
    <>
      <span className="lb-keep-size flex h-5 w-5 shrink-0 items-center justify-center">{icon}</span>
      <span className="min-w-0 truncate text-[12px] font-semibold">{children}</span>
    </>
  );
}

/** Nothing going on: until when he is free, or the date when no calendar is connected. */
function dayText(items: NowItem[], nowMs: number, connected: boolean, narrow: boolean): string {
  const next = items.find((i) => i.kind === "later" || i.kind === "meeting")?.event;
  if (next) return `${narrow ? "Until" : "Free until"} ${new Date(next.start).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
  const date = new Date(nowMs).toLocaleDateString([], narrow ? { weekday: "short", day: "numeric" } : { weekday: "long", month: "short", day: "numeric" });
  return connected && !narrow ? "Nothing else today" : date;
}
