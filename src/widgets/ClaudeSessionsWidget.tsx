// Claude sessions (Richard, 2026-12-09): one dot per Claude Code session on rec-dev that is doing something, from the
// claude-status endpoint (Settings › Integrations › Claude sessions URL). Amber: waiting on you. Grey, pulsing:
// working. Green: finished in the last 30 min. Click: every live session; a row opens it on claude.ai.

import { useCallback, useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { ipc, subscribe } from "../lib/ipc";
import { usePolled, usePreview, useSettings } from "../lib/hooks";
import { clearFinished, noteSessions } from "../lib/sessionsSignal";
import type { ClaudeSession, ClaudeSessionsData, WidgetProps } from "../types/lucent";

const MAX_DOTS = 6;
// Every working dot pulses in step (Richard, 2026-12-09: « flick on the same rhythm ... rn it's a bit messy »). A CSS
// animation starts when its dot mounts or turns « working », so dots drifted apart (59's per-render delay did not
// fix that). After each render every running dot pulse gets the same start time on the document timeline.
function pulseInStep() {
  for (const el of document.querySelectorAll<HTMLElement>(".lb-session-dot")) {
    for (const a of el.getAnimations()) if (a.startTime !== 0) a.startTime = 0;
  }
}
const STATE_LABEL: Record<ClaudeSession["state"], string> = { waiting: "Waiting on you", working: "Working", done: "Finished", idle: "Idle" };

const SAMPLE: ClaudeSessionsData = {
  generatedAt: "",
  sessions: [
    { id: "a", title: "Lucent fork with widgets", project: "general", state: "waiting", since: null, idleS: 120, url: null },
    { id: "b", title: "Recruiting digest fix", project: "src", state: "working", since: null, idleS: 4, url: null },
    { id: "c", title: "FNCE 1000 review", project: "general", state: "done", since: null, idleS: 600, url: null },
    { id: "d", title: "Custom instructions audit", project: "remote", state: "idle", since: null, idleS: 9000, url: null },
  ],
};

function ago(s: number): string {
  if (s < 60) return "now";
  if (s < 3600) return `${Math.round(s / 60)} min`;
  return `${Math.round(s / 3600)} h`;
}

export function ClaudeSessionsWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      ipc.claudeSessions().then(
        (d) => (setError(null), d),
        (e) => {
          setError(String(e));
          throw e;
        },
      ),
    [],
  );
  const configured = !!useSettings()?.providers?.claudeSessionsUrl?.trim();
  // Pushed as they change (`claude:sessions`: this PC's session folders watched, rec-dev long-polled; Richard,
  // 2026-12-10: « up to 10 seconds » of lag when this was polled every 20 s). The slow poll is only a safety net and
  // keeps the « idle for » times fresh while the list is open.
  const [live, setLive] = usePolled(load, open ? 5_000 : 60_000, !preview);
  useEffect(() => {
    if (preview) return;
    return subscribe("claude:sessions", (d) => {
      setError(null);
      setLive(d);
    });
  }, [preview, setLive]);
  const data = preview ? SAMPLE : live;
  // The bar edge glows green when a session finishes; opening the list counts as seen.
  useEffect(() => {
    if (!preview && live) noteSessions(live.sessions);
  }, [live, preview]);
  useEffect(() => {
    if (open) clearFinished();
  }, [open]);
  const all = data?.sessions ?? [];
  useEffect(pulseInStep);
  const active = all.filter((s) => s.state !== "idle");
  const waiting = active.filter((s) => s.state === "waiting").length;
  const unconfigured = !preview && !data && (!configured || error?.includes("unconfigured"));
  const title = unconfigured
    ? "Claude sessions: set the status URL in Settings, Integrations"
    : error && !data
      ? `Claude sessions: ${error}`
      : `Claude sessions: ${waiting ? `${waiting} waiting on you, ` : ""}${active.filter((s) => s.state === "working").length} working, ${active.filter((s) => s.state === "done").length} finished`;

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} hug title={title} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="lb-sessions flex h-full items-center gap-[5px]" data-testid="claude-sessions">
          {active.length === 0 ? (
            <span className="lb-session-dot" data-state={data ? "none" : "off"} />
          ) : (
            active.slice(0, MAX_DOTS).map((s) => <span key={s.id} className="lb-session-dot" data-state={s.state} />)
          )}
          {active.length > MAX_DOTS && <span className="text-[11px] font-semibold lb-muted">+{active.length - MAX_DOTS}</span>}
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={340} testId="claude-sessions-flyout">
        <div className="mb-1 flex items-baseline justify-between px-1">
          <span className="font-semibold">Claude sessions</span>
          <span className="text-[11px] lb-muted">{all.length} live</span>
        </div>
        {data?.remoteError && <div className="px-1 pb-1 text-[11px]" style={{ color: "var(--lb-red)" }}>rec-dev unreachable: {data.remoteError}</div>}
        {unconfigured ? (
          <div className="px-2 py-3 text-[12px] lb-muted">Set the Claude sessions URL in Settings, Integrations.</div>
        ) : !data ? (
          <div className="px-2 py-3 text-[12px] lb-muted">{error ?? "Loading"}</div>
        ) : all.length === 0 ? (
          <div className="px-2 py-3 text-[12px] lb-muted">No sessions running.</div>
        ) : (
          <div className="flex max-h-[360px] flex-col overflow-y-auto">
            {all.map((s) => (
              <button
                key={s.id}
                className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-1.5 text-start"
                disabled={!s.url}
                onClick={() => s.url && void ipc.openTarget(s.url)}
                title={s.url ? "Open on claude.ai" : undefined}
                style={{ opacity: s.state === "idle" ? 0.6 : 1 }}
              >
                <span className="lb-session-dot shrink-0" data-state={s.state} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[12.5px] font-semibold">{s.title}</span>
                  <span className="block truncate text-[11px] lb-muted">
                    {STATE_LABEL[s.state]} · {s.project}{s.local ? " · this PC" : ""} · {ago(s.idleS)}
                  </span>
                </span>
              </button>
            ))}
          </div>
        )}
      </Popover>
    </>
  );
}
