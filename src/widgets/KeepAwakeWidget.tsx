// « Keep awake »: stops the PC from sleeping (and, optionally, the screen from turning off) for a
// while or until turned off, without a third-party tray app. Backed by SetThreadExecutionState on a
// thread Herzbar owns (win32/keep_awake.rs): quitting Herzbar always lets the machine sleep again.
//
// Click the tile: on until turned off (or off). Right click, or the flyout's rows: 30 min, 1 h, 2 h,
// 4 h, and whether the screen stays on too.

import { Check, Coffee, Monitor } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { useLocalState, useNow, usePreview } from "../lib/hooks";
import type { KeepAwakeState, WidgetProps } from "../types/lucent";

const OFF: KeepAwakeState = { active: false, untilMs: null, display: false };
const TIMERS = [30, 60, 120, 240];

function left(untilMs: number, now: number): string {
  const min = Math.max(0, Math.ceil((untilMs - now) / 60_000));
  return min >= 60 ? `${Math.floor(min / 60)}h${String(min % 60).padStart(2, "0")}` : `${min}m`;
}

export function KeepAwakeWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const ref = useRef<HTMLDivElement | null>(null);
  const [state, setState] = useState<KeepAwakeState>(OFF);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The screen choice is remembered for the next time it is turned on.
  const [display, setDisplay] = useLocalState<boolean>("lucent.keepAwake.display", true);
  const now = useNow(state.active && state.untilMs ? 30_000 : 0);

  useEffect(() => {
    if (preview) return;
    void ipc.keepAwakeState().then(setState).catch(() => undefined);
    return subscribe("keepawake:update", setState);
  }, [preview]);

  const apply = (minutes: number | null, screen = display) => {
    if (preview) return;
    setError(null);
    ipc
      .keepAwakeSet(minutes, screen)
      .then(setState)
      .catch((e) => setError(errorMessage(e)));
  };

  const on = state.active;
  const title = error ?? (on ? (state.untilMs ? `Keeping awake · ${left(state.untilMs, now)} left` : "Keeping awake until turned off") : "Keep awake: off");

  return (
    <>
      <WidgetCard
        span={span}
        cardRef={ref}
        title={title}
        fit={on && state.untilMs ? "value" : "icon"}
        className="cursor-pointer"
        onClick={() => apply(on ? 0 : null)}
      >
        <div
          className="flex h-full w-full items-center justify-center gap-1.5"
          data-testid="keep-awake"
          data-on={on ? "" : undefined}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
            if (!preview) setOpen((o) => !o);
          }}
        >
          <Coffee size={17} strokeWidth={2.1} style={{ color: on ? "var(--lb-amber)" : undefined, opacity: on ? 1 : 0.6 }} />
          {on && state.untilMs && <span className="text-[11.5px] font-semibold tabular-nums">{left(state.untilMs, now)}</span>}
          {error && <span className="absolute end-[5px] top-[6px] h-1.5 w-1.5 rounded-full" style={{ background: "var(--lb-red)" }} aria-hidden />}
        </div>
      </WidgetCard>
      <Popover anchor={ref} open={open} onClose={() => setOpen(false)} width={220} testId="keep-awake-flyout">
        <div className="mb-1 px-2 pt-1 text-[12.5px] font-semibold">Keep awake</div>
        {[
          { label: "Until turned off", minutes: null as number | null, checked: on && !state.untilMs },
          ...TIMERS.map((m) => ({ label: m < 60 ? `${m} minutes` : `${m / 60} hour${m > 60 ? "s" : ""}`, minutes: m as number | null, checked: false })),
          { label: "Off", minutes: 0 as number | null, checked: !on },
        ].map((row) => (
          <button
            key={row.label}
            className="lb-menu-row flex h-[30px] w-full items-center gap-2.5 rounded-[8px] border-none bg-transparent px-2.5 text-start"
            onClick={() => {
              setOpen(false);
              apply(row.minutes);
            }}
          >
            <span className="w-3.5">{row.checked && <Check size={13} />}</span>
            <span className="flex-1">{row.label}</span>
          </button>
        ))}
        <div className="mx-2 my-1 h-px" style={{ background: "var(--lb-track)" }} />
        <button
          className="lb-menu-row flex h-[30px] w-full items-center gap-2.5 rounded-[8px] border-none bg-transparent px-2.5 text-start"
          onClick={() => {
            const next = !display;
            setDisplay(next);
            // Already on: re-apply with the same remaining time so the choice takes effect now.
            if (on) apply(state.untilMs ? Math.max(1, Math.ceil((state.untilMs - Date.now()) / 60_000)) : null, next);
          }}
        >
          <span className="w-3.5">{display && <Check size={13} />}</span>
          <Monitor size={13} className="opacity-80" />
          <span className="flex-1">Keep the screen on too</span>
        </button>
      </Popover>
    </>
  );
}
