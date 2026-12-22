// Claude sessions (Richard, 2026-12-09): one dot per Claude Code session on rec-dev that is doing something, from the
// claude-status endpoint (Settings › Integrations › Claude sessions URL). Amber: waiting on you. Grey, pulsing:
// working. Green: finished in the last 30 min. Click: every live session; a row opens it on claude.ai.
// Nested sessions (2026-12-10): a session started by another one is a small satellite dot on its parent's lower right
// (gone from the bar 10 min after it finishes), and an indented row under the parent in the list. The parent's dot
// takes an amber ring when a child waits on you, so a blocked child never hides behind a quiet parent.

import { Check, Copy } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { GhostButton } from "../components/panelKit";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { clockOrDay } from "../lib/stale";
import { usePolled, usePreview, useSettings } from "../lib/hooks";
import { clearFinished, dotState, needsYou, noteSessions, openSession, useUnread } from "../lib/sessionsSignal";
import { barChildren, childSummary, groupState, nest, type SessionNode } from "../lib/sessionNesting";
import type { ClaudeSession, ClaudeSessionsData, WidgetProps } from "../types/lucent";

// Richard, 2026-12-10: five dots « getting congested ». The bar keeps only sessions that are working or need him (a read,
// finished one lives in the list), at most 4 dots, then « +N ».
const MAX_DOTS = 4;
// Every working dot pulses in step (Richard, 2026-12-09: « flick on the same rhythm ... rn it's a bit messy »). A CSS
// animation starts when its dot mounts or turns « working », so dots drifted apart (59's per-render delay did not
// fix that). After each render every running dot pulse gets the same start time on the document timeline.
function pulseInStep() {
  for (const el of document.querySelectorAll<HTMLElement>(".lb-session-dot")) {
    for (const a of el.getAnimations()) if (a.startTime !== 0) a.startTime = 0;
  }
}
const STATE_LABEL: Record<ReturnType<typeof dotState>, string> = { waiting: "Needs you", reply: "Finished, not read yet", working: "Working", seen: "Finished", idle: "Idle" };

const SAMPLE: ClaudeSessionsData = {
  generatedAt: "",
  sessions: [
    { id: "a", title: "Herzbar fork with widgets", project: "general", state: "working", since: null, idleS: 120, url: null, bridge: "session_A" },
    { id: "a1", title: "Installation message", project: "lucent", state: "waiting", since: null, idleS: 30, url: null, parent: "session_A", ask: "Bash: Install build 96 on the Dell", approval: { id: "p1", tool: "Bash", summary: "git push -u origin claude/approvals" } },
    { id: "a2", title: "Codex review of the calendar change", project: "general", state: "done", since: null, idleS: 200, url: null, parentTitle: "Herzbar fork with widgets" },
    { id: "b", title: "Recruiting digest fix", project: "src", state: "working", since: null, idleS: 4, url: null },
    { id: "c", title: "FNCE 1000 review", project: "general", state: "done", since: null, idleS: 600, url: null, resume: "cd ~/general && claude --resume 0b1c2d3e-aaaa-4bbb-8ccc-0123456789ab" },
    { id: "d", title: "Custom instructions audit", project: "remote", state: "idle", since: null, idleS: 9000, url: null },
  ],
};

/** rec-dev's rows are its last answer: after this long without another they count as old. */
const REMOTE_OLD_MS = 2 * 60_000;

/** Pure. « as of 14:05 » when the status URL fails and its rows are old, else null (build 216). */
export function remoteOld(d: ClaudeSessionsData | null, now: number): string | null {
  if (!d?.remoteError || !d.remoteAt || now - d.remoteAt < REMOTE_OLD_MS) return null;
  return `as of ${clockOrDay(d.remoteAt, now)}`;
}

/** Pure. How full a session's context is (build 217): « context 75% » of the point where it compacts, or the tokens when
 *  that point is not known. Words only: amber and glow mean a session waits on him. */
export function contextLabel(s: Pick<ClaudeSession, "contextTokens" | "compactsAt">): { text: string; soon: boolean; note: string } | null {
  if (!s.contextTokens) return null;
  const k = (n: number) => `${Math.round(n / 1000)}k`;
  if (!s.compactsAt) return { text: `${k(s.contextTokens)} context`, soon: false, note: `${k(s.contextTokens)} tokens in its context` };
  const percent = Math.min(100, Math.round((s.contextTokens / s.compactsAt) * 100));
  const soon = percent >= 90;
  return { text: soon ? `compacts soon, ${percent}%` : `context ${percent}%`, soon, note: `${k(s.contextTokens)} of ${k(s.compactsAt)} tokens; at 100% it compacts: it goes on from a summary of the conversation` };
}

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
  // The bar edge glows while a session waits on him; opening the list counts replies as seen.
  useEffect(() => {
    if (!preview && live) noteSessions(live.sessions, Date.now(), !!remoteOld(live, Date.now()));
  }, [live, preview]);
  useEffect(() => {
    if (open) clearFinished();
  }, [open]);
  const all = data?.sessions ?? [];
  // Judged at each answer: the list is asked for again every minute, and every 5 s while open.
  const old = remoteOld(data, Date.now());
  useEffect(pulseInStep);
  const active = all.filter((s) => s.state !== "idle");
  const nodes = nest(all);
  const RANK = { waiting: 0, working: 1, done: 2, idle: 3 } as const;
  const unread = useUnread();
  const needsBar = (c: ClaudeSession) => c.state === "waiting" || c.state === "working" || unread.has(c.id);
  const onBar = nodes
    .filter((n) => needsBar(n.session) || barChildren(n).some(needsBar))
    .sort((a, b) => RANK[groupState(a)] - RANK[groupState(b)]);
  const waiting = active.filter((s) => s.state === "waiting").length;
  // The inbox (build 97): everything that needs him, waiting longest first.
  const inbox = needsYou(all, unread);
  const unconfigured = !preview && !data && (!configured || error?.includes("unconfigured"));
  const title = unconfigured
    ? "Claude sessions: set the status URL in Settings, Integrations"
    : error && !data
      ? `Claude sessions: ${error}`
      : `${old ? `rec-dev is not answering: its sessions are ${old}\n` : ""}Claude sessions: ${waiting ? `${waiting} waiting on you, ` : ""}${active.filter((s) => s.state === "working").length} working, ${active.filter((s) => s.state === "done").length} finished`;

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} hug title={title} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="lb-sessions flex h-full items-center gap-[5px]" data-testid="claude-sessions">
          {onBar.length === 0 ? (
            <span className="lb-session-dot" data-state={data ? "none" : "off"} />
          ) : (
            onBar.slice(0, MAX_DOTS).map((n) => <GroupDot key={n.session.id} node={n} old={!!old && !n.session.local} />)
          )}
          {onBar.length > MAX_DOTS && <span className="text-[11px] font-semibold lb-muted">+{onBar.length - MAX_DOTS}</span>}
          {inbox.length > 0 && (
            <span className="lb-sessions-count" data-testid="sessions-count" aria-label={`${inbox.length} need you`}>
              {inbox.length}
            </span>
          )}
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={340} testId="claude-sessions-flyout">
        <div className="mb-2 flex items-center justify-between gap-2 px-1">
          <span className="flex min-w-0 flex-col">
            <span className="truncate text-[13px] font-semibold leading-tight">Claude sessions</span>
            <span className="text-[10.5px] leading-tight lb-muted">{all.length} running</span>
          </span>
          <span className="lb-kbd" title="Goes to the session waiting longest for you; press again for the next">
            Win+Alt+C
          </span>
        </div>
        {data?.remoteError && <div className="px-1 pb-1 text-[11px]" style={{ color: "var(--lb-red)" }}>rec-dev unreachable{old ? `, its sessions are ${old}` : ""}: {data.remoteError}</div>}
        {unconfigured ? (
          <div className="px-2 py-3 text-[12px] lb-muted">Set the Claude sessions URL in Settings, Integrations.</div>
        ) : !data ? (
          <div className="px-2 py-3 text-[12px] lb-muted">{error ?? "Loading"}</div>
        ) : all.length === 0 ? (
          <div className="px-2 py-3 text-[12px] lb-muted">No sessions running.</div>
        ) : (
          <div className="flex max-h-[420px] flex-col overflow-y-auto">
            {inbox.length > 0 && (
              <section className="lb-inbox mb-2 flex flex-col gap-0.5" data-testid="sessions-inbox">
                <div className="flex items-center gap-2 px-2 pb-0.5 pt-1">
                  <span className="flex-1 text-[12px] font-semibold">Needs you</span>
                  <span className="lb-inbox-count">{inbox.length}</span>
                </div>
                {inbox.map((s) => (
                  <InboxRow key={s.id} s={s} old={!!old && !s.local} />
                ))}
              </section>
            )}
            {inbox.length > 0 && <div className="px-2 pb-0.5 text-[11px] font-semibold lb-muted">All sessions</div>}
            {nodes.map((n) => (
              <Group key={n.session.id} node={n} old={!!old} />
            ))}
          </div>
        )}
      </Popover>
    </>
  );
}

/** A top-level session's dot with its children as satellites (at most three). */
function GroupDot({ node, old }: { node: SessionNode; old: boolean }) {
  const unread = useUnread();
  const kids = barChildren(node);
  const needs = (c: ClaudeSession) => c.state === "waiting";
  const childWaiting = !needs(node.session) && kids.some(needs);
  // A parent that is idle itself but has busy children still shows: as a hollow dot.
  return (
    <span className="lb-session-group" data-kids={kids.length || undefined} data-old={old ? "" : undefined}>
      <span className="lb-session-dot" data-state={dotState(node.session, unread)} data-child-waiting={childWaiting ? "" : undefined} />
      {kids.length > 0 && (
        <span className="lb-session-sats" aria-hidden>
          {kids.slice(0, 3).map((c) => (
            <span key={c.id} className="lb-session-dot lb-session-sat" data-state={dotState(c, unread)} />
          ))}
        </span>
      )}
    </span>
  );
}

/** An inbox entry: the session, what it asks, how long it has waited. Click: open it. */
const VERB: Record<string, string> = { Bash: "Wants to run", PowerShell: "Wants to run", Edit: "Wants to edit", Write: "Wants to write", NotebookEdit: "Wants to edit", WebFetch: "Wants to open", WebSearch: "Wants to search", Read: "Wants to read" };

const UNSEEN = new Set(["Edit", "Write", "NotebookEdit"]);

/** Build 158: answer the session's permission prompt here. Claude's own prompt stays open; the first answer wins. */
function ApprovalBar({ s }: { s: ClaudeSession }) {
  const preview = usePreview();
  const [sent, setSent] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const a = s.approval;
  if (!a || sent === a.id) return null;
  const decide = (allow: boolean) => {
    setError(null);
    setSent(a.id);
    if (preview) return;
    void ipc.claudeApprovalDecide(a.id, allow).catch((e) => {
      setSent(null);
      setError(String(e));
    });
  };
  return (
    <div className="mb-1 ms-[26px] me-2 flex flex-col gap-1" data-testid="session-approval">
      <div className="text-[11.5px] lb-muted">
        {VERB[a.tool] ?? `Wants to use ${a.tool}`}
        {UNSEEN.has(a.tool) && !a.change && " (the change is too long to show here: answer it in Claude)"}
      </div>
      {/* All of it, as written: what is approved is what is shown. */}
      <pre className="m-0 max-h-[120px] overflow-auto whitespace-pre-wrap break-all rounded-md px-2 py-1 font-mono text-[11px]" style={{ background: "color-mix(in srgb, var(--lb-text) 8%, transparent)" }} data-testid="approval-what">
        {a.summary}
      </pre>
      {a.change && (
        <pre className="m-0 max-h-[160px] overflow-auto whitespace-pre-wrap break-all rounded-md px-2 py-1 font-mono text-[11px]" style={{ background: "color-mix(in srgb, var(--lb-text) 8%, transparent)" }} data-testid="approval-change">
          {a.change.split("\n").map((line, i) => (
            <span key={i} className="block" style={{ color: line.startsWith("+ ") ? "var(--lb-green)" : line.startsWith("- ") ? "var(--lb-red)" : undefined }}>
              {line || " "}
            </span>
          ))}
        </pre>
      )}
{(!UNSEEN.has(a.tool) || a.change) && (
            <div className="flex gap-1.5">
        <GhostButton tone="accent" testId="approval-allow" onClick={() => decide(true)}>
          Approve
        </GhostButton>
        <GhostButton testId="approval-deny" onClick={() => decide(false)}>
          Deny
        </GhostButton>
      </div>
      )}
      {error && <div className="text-[11px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
    </div>
  );
}

function InboxRow({ s, old }: { s: ClaudeSession; old: boolean }) {
  const look = dotState(s, useUnread());
  return (
    <>
    <button
      className="lb-row lb-session-line lb-focus flex w-full items-start gap-2.5 rounded-lg border-none bg-transparent px-2 py-1.5 text-start"
      data-old={old ? "" : undefined}
      onClick={() => void openSession(s)}
      title={s.ask ? `${s.title}\n${s.ask}` : "Open in Claude"}
      data-testid="inbox-row"
    >
      <span className="lb-session-dot mt-[5px] shrink-0" data-state={look} />
      <span className="min-w-0 flex-1">
        <span className="flex items-baseline gap-2">
          <span className="min-w-0 flex-1 truncate text-[12.5px] font-semibold">{s.title}</span>
          <span className="shrink-0 text-[10.5px] lb-muted">{ago(s.idleS)}</span>
        </span>
        <span className="lb-clamp-2 block text-[11.5px]" style={{ color: look === "waiting" ? "var(--lb-text)" : "var(--lb-muted)" }}>
          {s.ask ?? STATE_LABEL[look]}
        </span>
      </span>
    </button>
    <ApprovalBar s={s} />
    </>
  );
}

/** Copies the command that opens a finished session in a terminal (build 216). */
function CopyResume({ s }: { s: ClaudeSession }) {
  const preview = usePreview();
  const [result, setResult] = useState<"copied" | string | null>(null);
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(null), result === "copied" ? 1500 : 5000);
    return () => window.clearTimeout(timer);
  }, [result]);
  if (!s.resume || (s.state !== "done" && s.state !== "idle")) return null;
  const copy = () => {
    if (preview) return;
    void ipc.copyText(s.resume!).then(() => setResult("copied"), (e) => setResult(errorMessage(e)));
  };
  const failed = result !== null && result !== "copied";
  return (
    <button
      type="button"
      className="lb-session-copy lb-focus flex shrink-0 items-center gap-1 rounded-md border-none bg-transparent px-1.5 py-1 text-[10.5px] font-semibold"
      style={{ color: failed ? "var(--lb-red)" : result ? "var(--lb-green)" : "var(--lb-text)" }}
      data-done={result ? "" : undefined}
      data-testid="session-copy"
      aria-label="Copy resume command"
      title={failed ? `Not copied: ${result}` : `Copy the command that continues it in a terminal on ${s.local ? "this PC" : "rec-dev"}. Close it where it is open first.\n${s.resume}`}
      onClick={copy}
    >
      {result === "copied" ? <Check size={12} strokeWidth={2.6} /> : <Copy size={12} strokeWidth={2.2} />}
      {result && <span role="status">{failed ? "Not copied" : "Copied"}</span>}
    </button>
  );
}

function Row({ s, child, old }: { s: ClaudeSession; child?: boolean; old: boolean }) {
  const look = dotState(s, useUnread());
  const context = contextLabel(s);
  return (
    <div className="lb-session-line flex min-w-0 items-center" data-old={old ? "" : undefined}>
    <button
      className="lb-row lb-focus flex min-w-0 flex-1 items-center gap-2.5 rounded-lg border-none bg-transparent py-1.5 text-start"
      onClick={() => void openSession(s)}
      title="Open in Claude"
      style={{ opacity: s.state === "idle" ? 0.6 : 1, paddingInline: child ? "6px 8px" : "8px" }}
      data-testid={child ? "session-child" : "session-row"}
    >
      <span className={child ? "lb-session-dot lb-session-sat shrink-0" : "lb-session-dot shrink-0"} data-state={look} />
      <span className="min-w-0 flex-1">
        <span className={`block truncate font-semibold ${child ? "text-[12px]" : "text-[12.5px]"}`}>{s.title}</span>
        <span className="flex items-baseline gap-2 text-[11px] lb-muted">
          <span className="min-w-0 flex-1 truncate">
            {STATE_LABEL[look]} · {s.project}
            {s.local ? " · this PC" : ""} · {ago(s.idleS)}
          </span>
          {context && (
            <span className="shrink-0 tabular-nums" data-testid="session-context" title={context.note} style={context.soon ? { color: "var(--lb-text)", fontWeight: 700 } : undefined}>
              {context.text}
            </span>
          )}
        </span>
      </span>
    </button>
    <CopyResume s={s} />
    </div>
  );
}

/** A session and, under it, the sessions it started: indented on a thin tree line, foldable. */
function Group({ node, old }: { node: SessionNode; old: boolean }) {
  const kids = node.children;
  const needsYou = kids.some((c) => c.state === "waiting");
  const [open, setOpen] = useState(() => kids.some((c) => c.state !== "idle"));
  return (
    <div className="flex flex-col">
      <div className="flex items-center">
        <div className="min-w-0 flex-1">
          <Row s={node.session} old={old && !node.session.local} />
        </div>
        {kids.length > 0 && (
          <button
            type="button"
            className="lb-focus shrink-0 rounded-md border-none px-1.5 py-0.5 text-[10.5px] font-semibold"
            style={{ background: "var(--lb-track)", color: needsYou ? "var(--lb-amber)" : "var(--lb-muted)" }}
            aria-expanded={open}
            onClick={() => setOpen((o) => !o)}
            title={`${childSummary(kids)}. ${open ? "Hide" : "Show"} the sessions it started`}
          >
            {needsYou ? "● " : ""}
            {kids.length} {open ? "▾" : "▸"}
          </button>
        )}
      </div>
      {open && kids.length > 0 && (
        <div className="lb-session-children" data-testid="session-children">
          {kids.map((c) => (
            <Row key={c.id} s={c} child old={old && !c.local} />
          ))}
        </div>
      )}
    </div>
  );
}
