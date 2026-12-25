// « My stack »: the services a working day runs on, as dock tiles.
//
// * Tasks (Todoist): today + overdue, complete a task from the flyout.
// * Pull requests (GitHub): open PRs with their CI and review state, plus review requests.
// * Alerts (ntfy): push alerts from scripts and servers, unread since the flyout was last opened.
// * Stack feed: any JSON endpoint speaking the small feed format (src-tauri/src/providers/stack.rs).
// * Web panel: one of your own web apps in a pop-out window above the tile.
//
// Data comes from the Rust poller (`provider:update`); tokens never reach the webview.

import { Bell, Check, ChevronDown, CircleCheck, ExternalLink, GitPullRequest, Globe, ListChecks, Rss } from "lucide-react";
import { Fragment, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { openSettings, Popover, ProviderState, WidgetCard } from "../components/ui";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState, usePreview, useProvider, useSettings } from "../lib/hooks";
import type {
  CiState,
  FeedStatus,
  GithubPrsData,
  NtfyData,
  NtfyMessage,
  StackFeedsData,
  StackLink,
  TodoistData,
  TodoistTask,
  WidgetProps,
} from "../types/lucent";

// ------------------------------------------------------------------------------------ shared bits

const STATUS_COLOR: Record<FeedStatus, string> = {
  ok: "var(--lb-green)",
  warn: "var(--lb-amber)",
  alert: "var(--lb-red)",
  idle: "var(--lb-muted)",
};

const CI_COLOR: Record<CiState, string> = {
  pass: "var(--lb-green)",
  fail: "var(--lb-red)",
  running: "var(--lb-amber)",
  none: "rgba(127,127,127,.55)",
};

const TODOIST_PRIORITY: Record<number, string> = { 4: "#D1453B", 3: "#EB8909", 2: "#246FE0", 1: "rgba(127,127,127,.7)" };

function Glyph(props: { children: ReactNode; color: string }) {
  return (
    <div className="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[7px]" style={{ background: props.color }}>
      {props.children}
    </div>
  );
}

function Badge(props: { n: number; color?: string }) {
  if (props.n <= 0) return null;
  return (
    <span
      className="absolute -end-1.5 -top-1.5 min-w-[15px] rounded-full px-1 text-center font-bold text-white tabular-nums"
      style={{ background: props.color ?? "var(--lb-accent)", fontSize: 9, lineHeight: "15px" }}
    >
      {props.n > 99 ? "99+" : props.n}
    </span>
  );
}

function Dot(props: { color: string; size?: number; pulse?: boolean }) {
  const size = props.size ?? 7;
  return (
    <span
      aria-hidden
      className={`inline-block shrink-0 rounded-full ${props.pulse ? "lb-stack-pulse" : ""}`}
      style={{ width: size, height: size, background: props.color }}
    />
  );
}

/** Two lines: the value and a muted caption, truncating cleanly at any span. */
function Lines(props: { top: ReactNode; bottom?: ReactNode; topStyle?: CSSProperties }) {
  return (
    <div className="min-w-0 flex-1 leading-tight">
      <div className="truncate font-semibold tabular-nums" style={props.topStyle}>{props.top}</div>
      {props.bottom != null && <div className="truncate lb-muted" style={{ fontSize: "var(--lb-small)" }}>{props.bottom}</div>}
    </div>
  );
}

function FlyoutHeader(props: { title: string; action?: { label: string; onClick: () => void } }) {
  return (
    <div className="mb-1.5 flex items-center gap-2 px-1">
      <span className="text-[12.5px] font-semibold">{props.title}</span>
      {props.action && (
        <button className="lb-focus ms-auto flex items-center gap-1 rounded-md border-none bg-transparent px-1.5 py-0.5 text-[11.5px] lb-muted hover:opacity-100" onClick={props.action.onClick}>
          {props.action.label}
          <ExternalLink size={11} />
        </button>
      )}
    </div>
  );
}

function Row(props: { children: ReactNode; onClick?: () => void; title?: string }) {
  return (
    <li
      title={props.title}
      onClick={props.onClick}
      className={`flex items-center gap-2.5 rounded-[8px] px-2 py-1.5 ${props.onClick ? "lb-stack-row cursor-pointer" : ""}`}
      style={{ background: "var(--lb-card)" }}
    >
      {props.children}
    </li>
  );
}

function Empty(props: { children: ReactNode }) {
  return <div className="px-2 py-4 text-center text-[12px] lb-muted">{props.children}</div>;
}

function List(props: { children: ReactNode }) {
  return <ul className="lb-thin-scroll flex max-h-[360px] flex-col gap-1.5 overflow-y-auto">{props.children}</ul>;
}

function ago(unixSeconds: number, now = Date.now()): string {
  const s = Math.max(0, Math.round(now / 1000 - unixSeconds));
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

function dueLabel(task: TodoistTask): string | null {
  if (task.deadline) {
    const d = new Date(`${task.deadline}T12:00:00`);
    if (!Number.isNaN(d.getTime())) return `Due ${d.toLocaleDateString([], { weekday: "short", month: "numeric", day: "numeric" })}`;
  }
  if (!task.due) return null;
  if (task.overdue) return "Overdue";
  const time = task.due.length > 10 ? new Date(task.due) : null;
  return time && !Number.isNaN(time.getTime()) ? time.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : "Today";
}

/** Clickable tile wrapper shared by the flyout widgets (keyboard: Enter / Space). */
function useFlyout() {
  const ref = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const preview = usePreview();
  const toggle = () => !preview && setOpen((o) => !o);
  return { ref, open, setOpen, toggle, preview };
}

function Tile(props: { span: WidgetProps["span"]; cardRef: React.RefObject<HTMLDivElement | null>; title: string; onClick: () => void; alert?: "warn" | "critical" | null; fit?: "icon" | "value"; stale?: string | null; children: ReactNode }) {
  return (
    <WidgetCard span={props.span} stale={props.stale} cardRef={props.cardRef} title={props.title} onClick={props.onClick} alert={props.alert} fit={props.fit ?? "icon"} className="cursor-pointer">
      {props.children}
    </WidgetCard>
  );
}

// ------------------------------------------------------------------------------------ Tasks

const TODOIST_RED = "#E44332";

// Filter chips (Richard, 2026-12-09: « change to diff filters just like the daily dashboard »). The tile and its count
// stay on Now; a chip fetches its view when picked. The pick is remembered per tile. Read-only toward Todoist.
let viewsCache: [string, string][] | null = null;

export function TodoistWidget({ span, instance }: WidgetProps) {
  const view = useProvider<TodoistData>("todoist");
  const f = useFlyout();
  const [done, setDone] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [viewKey, setViewKey] = useLocalState<string>(`lucent.todoist.view.${instance.instanceId}`, "now");
  const [views, setViews] = useState<[string, string][]>(viewsCache ?? [["now", "Now"]]);
  const [picked, setPicked] = useState<{ key: string; data: TodoistData } | null>(null);
  const [loading, setLoading] = useState(false);
  const [reload, setReload] = useState(0);
  const preview = usePreview();

  useEffect(() => {
    if (!f.open || preview || viewsCache) return;
    ipc.todoistViews().then(
      (v) => {
        viewsCache = v;
        setViews(v);
      },
      () => undefined,
    );
  }, [f.open, preview]);

  useEffect(() => {
    if (!f.open || preview || viewKey === "now") return;
    let live = true;
    setLoading(true);
    ipc.todoistView(viewKey).then(
      (data) => {
        if (!live) return;
        setPicked({ key: viewKey, data });
        setLoading(false);
        setError(null);
      },
      (e) => {
        if (!live) return;
        setLoading(false);
        setError(errorMessage(e));
      },
    );
    return () => {
      live = false;
    };
  }, [f.open, viewKey, preview, reload]);
  const glyph = (
    <Glyph color={TODOIST_RED}>
      <ListChecks size={13} color="#fff" strokeWidth={2.4} />
    </Glyph>
  );
  if (!view.data) return <ProviderState span={span} providerId="todoist" glyph={glyph} name="Todoist" status={view.status} error={view.error} tab="integrations" />;

  // `done` holds completions in flight only: once the refreshed list arrives the task is gone from it.
  const tasks = view.data.tasks.filter((t) => !done.has(t.id));
  const remaining = Math.max(0, view.data.total - (view.data.tasks.length - tasks.length));
  const overdue = tasks.filter((t) => t.overdue).length;
  const next = tasks[0];
  // The flyout's list: Now (the tile's own data) or the picked chip's.
  const onNow = viewKey === "now";
  const listData = onNow ? view.data : picked?.key === viewKey ? picked.data : null;
  const listTasks = listData ? listData.tasks.filter((t) => !done.has(t.id)) : [];
  const listTotal = listData ? Math.max(0, listData.total - (listData.tasks.length - listTasks.length)) : 0;
  const viewLabel = views.find(([k]) => k === viewKey)?.[1] ?? "Now";
  const complete = (task: TodoistTask) => {
    setDone((d) => new Set(d).add(task.id));
    setError(null);
    const settle = () =>
      setDone((d) => {
        const n = new Set(d);
        n.delete(task.id);
        return n;
      });
    ipc
      .todoistClose(task.id)
      .then((result) => {
        // Simulation keeps sample tasks: leave the ticked one hidden there; live data dropped it already.
        if (result?.status !== "simulated") settle();
        if (!onNow) setReload((n) => n + 1);
      })
      .catch((e) => {
        settle();
        setError(errorMessage(e));
      });
  };

  return (
    <>
      <Tile span={span} stale={view.stale} cardRef={f.ref} onClick={f.toggle} title={view.error ?? `${remaining} due${overdue ? `, ${overdue} overdue` : ""}`}>
        <div className="flex w-full min-w-0 items-center gap-2">
          <div className="relative">
            {glyph}
            {span === "1x1" && <Badge n={remaining} color={overdue ? "var(--lb-red)" : undefined} />}
          </div>
          {span !== "1x1" &&
            (remaining === 0 ? (
              <Lines top="All clear" bottom={view.stale ?? "Nothing due now"} />
            ) : (
              <Lines
                top={next?.content ?? `${remaining} tasks`}
                bottom={
                  view.stale ?? <>
                    <span style={{ color: overdue ? "var(--lb-red)" : undefined }}>{overdue ? `${overdue} overdue · ` : ""}</span>
                    {`${remaining} due`}
                  </>
                }
                topStyle={{ fontWeight: 600 }}
              />
            ))}
          {span === "3x1" && tasks[1] && (
            <div className="flex h-full min-w-0 flex-1 items-center border-l ps-2" style={{ borderColor: "rgba(128,128,128,0.35)" }} data-testid="todoist-second">
              <Lines top={tasks[1].content} bottom={dueLabel(tasks[1]) ?? "Next"} topStyle={{ fontWeight: 600 }} />
            </div>
          )}
        </div>
      </Tile>
      <Popover anchor={f.ref} open={f.open} onClose={() => f.setOpen(false)} width={320} testId="todoist-flyout">
        <FlyoutHeader title={`${onNow ? "Tasks" : viewLabel} · ${listData ? listTotal : "…"}`} action={{ label: "Todoist", onClick: () => void ipc.openTarget("todoist-app") }} />
        {views.length > 1 && (
          <div className="mb-1.5 flex flex-wrap gap-1 px-1" role="tablist" data-testid="todoist-views">
            {views.map(([key, label]) => (
              <button
                key={key}
                role="tab"
                aria-selected={key === viewKey}
                className="lb-focus shrink-0 rounded-full border-none px-2.5 py-[3px] text-[11.5px]"
                style={key === viewKey ? { background: "var(--lb-accent)", color: "#fff", fontWeight: 600 } : { background: "var(--lb-track)", color: "var(--lb-text)" }}
                onClick={() => setViewKey(key)}
              >
                {label}
              </button>
            ))}
          </div>
        )}
        {!listData ? (
          <Empty>{loading ? "Loading…" : error ?? "Loading…"}</Empty>
        ) : listTasks.length === 0 ? (
          <Empty>
            <CircleCheck size={18} className="mx-auto mb-1" style={{ color: "var(--lb-green)" }} />
            {onNow ? "Nothing due now." : `Nothing in ${viewLabel}.`}
          </Empty>
        ) : (
          <List>
            {listTasks.map((task, i) => (
              <Fragment key={task.id}>
              {task.section && task.section !== listTasks[i - 1]?.section && (
                <li className="list-none px-2 pt-1.5 text-[10.5px] font-semibold uppercase tracking-wide lb-muted first:pt-0">{task.section}</li>
              )}
              <Row title={task.content}>
                <button
                  aria-label={`Complete ${task.content}`}
                  className="lb-focus flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full border-[1.5px] bg-transparent p-0 lb-stack-check"
                  style={{ borderColor: TODOIST_PRIORITY[task.priority] ?? TODOIST_PRIORITY[1] }}
                  onClick={(e) => {
                    e.stopPropagation();
                    complete(task);
                  }}
                >
                  <Check size={10} strokeWidth={3} style={{ color: TODOIST_PRIORITY[task.priority] ?? TODOIST_PRIORITY[1] }} />
                </button>
                <button className="min-w-0 flex-1 border-none bg-transparent p-0 text-start leading-tight" onClick={() => void ipc.openTarget(task.url)}>
                  <div className="truncate text-[12.5px]">{task.content}</div>
                  {dueLabel(task) && (
                    <div className="text-[11px]" style={{ color: task.overdue ? "var(--lb-red)" : "var(--lb-green)" }}>
                      {dueLabel(task)}
                    </div>
                  )}
                </button>
              </Row>
              </Fragment>
            ))}
          </List>
        )}
        {error && <div className="mt-1.5 px-1 text-[11px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
      </Popover>
    </>
  );
}

// ------------------------------------------------------------------------------------ Pull requests

const REVIEW_LABEL: Record<string, string> = { approved: "Approved", changes_requested: "Changes", review_required: "Review" };

export function PullRequestsWidget({ span }: WidgetProps) {
  const view = useProvider<GithubPrsData>("github_prs");
  const f = useFlyout();
  const glyph = (
    <Glyph color="#24292F">
      <GitPullRequest size={13} color="#fff" strokeWidth={2.4} />
    </Glyph>
  );
  if (!view.data) return <ProviderState span={span} providerId="github_prs" glyph={glyph} name="Pull requests" status={view.status} error={view.error} tab="integrations" />;
  const d = view.data;
  const worst: CiState = d.failing > 0 ? "fail" : d.running > 0 ? "running" : d.prs.some((p) => p.ci === "pass") ? "pass" : "none";
  const caption = [d.failing && `${d.failing} failing`, d.running && `${d.running} running`, d.reviewRequested && `${d.reviewRequested} to review`].filter(Boolean).join(" · ") || "All checks green";

  return (
    <>
      <Tile span={span} stale={view.stale} cardRef={f.ref} onClick={f.toggle} alert={d.failing > 0 ? "critical" : null} title={view.error ?? `${d.open} open PRs · ${caption}`}>
        <div className="flex w-full min-w-0 items-center gap-2">
          <div className="relative">
            {glyph}
            {span === "1x1" && <Badge n={d.reviewRequested || d.open} color={d.reviewRequested ? "var(--lb-accent)" : "rgba(110,118,129,.9)"} />}
          </div>
          {span !== "1x1" && (
            <Lines
              top={
                <span className="flex items-center gap-1.5">
                  {d.open} open <Dot color={CI_COLOR[worst]} pulse={worst === "running"} />
                </span>
              }
              bottom={caption}
            />
          )}
        </div>
      </Tile>
      <Popover anchor={f.ref} open={f.open} onClose={() => f.setOpen(false)} width={360} testId="prs-flyout">
        <FlyoutHeader title={`Pull requests · ${d.open}`} action={{ label: d.reviewRequested ? `${d.reviewRequested} to review` : "GitHub", onClick: () => void ipc.openTarget(d.reviewRequested ? "https://github.com/pulls/review-requested" : "https://github.com/pulls") }} />
        {d.prs.length === 0 ? (
          <Empty>No open pull requests.</Empty>
        ) : (
          <List>
            {d.prs.map((pr) => (
              <Row key={`${pr.repo}#${pr.number}`} onClick={() => void ipc.openTarget(pr.url)} title={pr.title}>
                <Dot color={CI_COLOR[pr.ci]} size={8} pulse={pr.ci === "running"} />
                <div className="min-w-0 flex-1 leading-tight">
                  <div className="truncate text-[12.5px]" style={{ opacity: pr.draft ? 0.6 : 1 }}>{pr.title}</div>
                  <div className="truncate text-[11px] lb-muted">
                    {pr.repo}#{pr.number}
                    {pr.draft ? " · draft" : ""}
                  </div>
                </div>
                {pr.review && REVIEW_LABEL[pr.review] && (
                  <span
                    className="shrink-0 rounded-full px-1.5 text-[10px] font-semibold leading-[16px]"
                    style={{
                      background: pr.review === "approved" ? "rgba(46,160,67,.18)" : pr.review === "changes_requested" ? "rgba(248,81,73,.18)" : "var(--lb-track)",
                      color: pr.review === "approved" ? "var(--lb-green)" : pr.review === "changes_requested" ? "var(--lb-red)" : undefined,
                    }}
                  >
                    {REVIEW_LABEL[pr.review]}
                  </span>
                )}
              </Row>
            ))}
          </List>
        )}
      </Popover>
    </>
  );
}

// ------------------------------------------------------------------------------------ Alerts (ntfy)

function priorityColor(p: number): string {
  return p >= 5 ? "var(--lb-red)" : p >= 4 ? "var(--lb-amber)" : "var(--lb-accent)";
}

export function AlertsWidget({ span }: WidgetProps) {
  const view = useProvider<NtfyData>("ntfy");
  const f = useFlyout();
  // Shared by every Alerts tile (and every dock): opening one flyout marks all as read.
  const [seen, setSeen] = useLocalState<number>("lucent.ntfy.seen", 0);
  const glyph = (
    <Glyph color="#317F6F">
      <Bell size={13} color="#fff" strokeWidth={2.4} />
    </Glyph>
  );
  const messages = view.data?.messages ?? [];
  const unread = useMemo(() => messages.filter((m) => m.time > seen), [messages, seen]);
  if (!view.data) return <ProviderState span={span} providerId="ntfy" glyph={glyph} name="Alerts" status={view.status} error={view.error} tab="integrations" />;

  const top = unread.reduce((p, m) => Math.max(p, m.priority), 0);
  const latest: NtfyMessage | undefined = messages[0];
  const open = () => {
    if (!f.open && messages.length) setSeen(messages[0].time);
    f.toggle();
  };

  return (
    <>
      <Tile span={span} stale={view.stale} cardRef={f.ref} onClick={open} alert={top >= 5 ? "critical" : null} title={view.error ?? (unread.length ? `${unread.length} new alerts` : "No new alerts")}>
        <div className="flex w-full min-w-0 items-center gap-2">
          <div className="relative">
            {glyph}
            {span === "1x1" && <Badge n={unread.length} color={top ? priorityColor(top) : undefined} />}
          </div>
          {span !== "1x1" &&
            (latest ? (
              <Lines
                top={latest.title ?? latest.message}
                topStyle={{ color: unread.length ? undefined : "inherit", opacity: unread.length ? 1 : 0.75 }}
                bottom={`${unread.length ? `${unread.length} new · ` : ""}${ago(latest.time)} ago`}
              />
            ) : (
              <Lines top="Quiet" bottom={view.stale ?? "No alerts in 24h"} />
            ))}
        </div>
      </Tile>
      <Popover anchor={f.ref} open={f.open} onClose={() => f.setOpen(false)} width={340} testId="ntfy-flyout">
        <FlyoutHeader title="Alerts · last 24h" />
        {messages.length === 0 ? (
          <Empty>Nothing in the last 24 hours.</Empty>
        ) : (
          <List>
            {messages.map((m) => (
              <Row key={m.id} onClick={m.url ? () => void ipc.openTarget(m.url as string) : undefined} title={m.message}>
                <Dot color={priorityColor(m.priority)} size={8} />
                <div className="min-w-0 flex-1 leading-tight">
                  <div className="truncate text-[12.5px] font-medium">{m.title ?? m.message}</div>
                  {m.title && <div className="line-clamp-2 text-[11px] lb-muted">{m.message}</div>}
                </div>
                <span className="shrink-0 self-start text-[10.5px] tabular-nums lb-muted">{ago(m.time)}</span>
              </Row>
            ))}
          </List>
        )}
      </Popover>
    </>
  );
}

// ------------------------------------------------------------------------------------ Stack feed

/** The link this tile shows: its own pick when still configured, else the first one. */
function usePick(instanceId: string, kind: string, links: StackLink[]): [StackLink | undefined, (id: string) => void] {
  const [picked, setPicked] = useLocalState<string>(`lucent.${kind}.${instanceId}`, "");
  return [links.find((l) => l.id === picked) ?? links[0], setPicked];
}

function Picker(props: { links: StackLink[]; current?: string; onPick: (id: string) => void }) {
  if (props.links.length < 2) return null;
  return (
    <div className="mt-2 flex flex-wrap gap-1 px-1">
      {props.links.map((l) => (
        <button
          key={l.id}
          className="lb-focus rounded-full border-none px-2 py-0.5 text-[11px]"
          style={{ background: l.id === props.current ? "var(--lb-accent)" : "var(--lb-track)", color: l.id === props.current ? "#fff" : undefined }}
          onClick={() => props.onPick(l.id)}
        >
          {l.name || l.id}
        </button>
      ))}
    </div>
  );
}

export function StackFeedWidget({ span, instance }: WidgetProps) {
  const view = useProvider<StackFeedsData>("stack_feeds");
  const settings = useSettings();
  const f = useFlyout();
  const feeds = view.data?.feeds ?? [];
  const links: StackLink[] = feeds.map((x) => ({ id: x.id, name: x.name, url: "" }));
  const [pick, setPick] = usePick(instance.instanceId, "feed", links);
  const glyph = (
    <Glyph color="var(--lb-accent)">
      <Rss size={12} color="#fff" strokeWidth={2.6} />
    </Glyph>
  );
  if (!view.data) return <ProviderState span={span} providerId="stack_feeds" glyph={glyph} name="Stack feed" status={view.status} error={view.error} tab="integrations" />;
  const feed = feeds.find((x) => x.id === pick?.id);
  const d = feed?.data;
  const status: FeedStatus = feed?.error ? "alert" : d?.status ?? "idle";
  const name = d?.title ?? feed?.name ?? "Feed";
  const configuredUrl = settings?.providers.stackFeeds.find((x) => x.id === feed?.id)?.url;

  return (
    <>
      <Tile span={span} stale={view.stale} cardRef={f.ref} onClick={f.toggle} alert={status === "alert" ? "critical" : null} fit="value" title={feed?.error ?? d?.detail ?? name}>
        <div className="flex w-full min-w-0 items-center gap-2">
          {glyph}
          <Lines
            top={
              <span className="flex items-center gap-1.5">
                {d?.value ?? (feed?.error ? "!" : "–")}
                {span !== "1x1" && d?.unit && <span className="font-normal lb-muted">{d.unit}</span>}
                <Dot color={STATUS_COLOR[status]} size={6} />
              </span>
            }
            topStyle={{ fontSize: "var(--lb-large)" }}
            bottom={span === "1x1" ? undefined : feed?.error ? "Feed error" : d?.detail ?? name}
          />
        </div>
      </Tile>
      <Popover anchor={f.ref} open={f.open} onClose={() => f.setOpen(false)} width={340} testId="feed-flyout">
        <FlyoutHeader title={name} action={d?.url ? { label: "Open", onClick: () => void ipc.openTarget(d.url as string) } : undefined} />
        {feed?.error && <div className="mb-1.5 px-1 text-[11.5px]" style={{ color: "var(--lb-red)" }} title={configuredUrl}>{feed.error}</div>}
        {d && d.items.length === 0 && !feed?.error && <Empty>{d.detail ?? "No items."}</Empty>}
        {d && d.items.length > 0 && (
          <List>
            {d.items.map((item, i) => (
              <Row key={`${i}-${item.title}`} onClick={item.url ? () => void ipc.openTarget(item.url as string) : undefined} title={item.title}>
                <Dot color={STATUS_COLOR[item.status]} />
                <div className="min-w-0 flex-1 leading-tight">
                  <div className="truncate text-[12.5px]">{item.title}</div>
                  {item.detail && <div className="truncate text-[11px] lb-muted">{item.detail}</div>}
                </div>
              </Row>
            ))}
            {d.totalItems > d.items.length && <div className="px-1 text-[11px] lb-muted">+{d.totalItems - d.items.length} more</div>}
          </List>
        )}
        <Picker links={links} current={feed?.id} onPick={setPick} />
      </Popover>
    </>
  );
}

// ------------------------------------------------------------------------------------ Web panel

const PANEL_SIZE = { width: 440, height: 640 };

function monogram(link: StackLink): string {
  const base = link.name.trim() || (() => {
    try {
      return new URL(link.url).hostname.replace(/^www\./, "");
    } catch {
      return "?";
    }
  })();
  return base.slice(0, 1).toUpperCase();
}

/** Stable hue per panel, so several panel tiles are told apart at a glance. */
function hue(id: string): number {
  let h = 0;
  for (const c of id) h = (h * 31 + c.charCodeAt(0)) % 360;
  return h;
}

export function WebPanelWidget({ span, instance }: WidgetProps) {
  const settings = useSettings();
  const preview = usePreview();
  const links = settings?.webPanels ?? [];
  const [pick, setPick] = usePick(instance.instanceId, "panel", links);
  const ref = useRef<HTMLDivElement | null>(null);
  const [chooser, setChooser] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!pick) {
    return (
      <WidgetCard span={span} title="Add a web panel in Settings › Integrations" onClick={() => !preview && openSettings("integrations")} className="cursor-pointer">
        <div className="flex min-w-0 items-center gap-2">
          <Glyph color="var(--lb-track)">
            <Globe size={13} strokeWidth={2.2} />
          </Glyph>
          {span !== "1x1" && <Lines top="Web panel" bottom="Set up in Settings" />}
        </div>
      </WidgetCard>
    );
  }

  const toggle = () => {
    if (preview || !ref.current) return;
    const r = ref.current.getBoundingClientRect();
    setError(null);
    ipc.toggleWebPanel(pick.url, [r.left, r.top, r.width, r.height], PANEL_SIZE.width, PANEL_SIZE.height).catch((e) => setError(errorMessage(e)));
  };
  const h = hue(pick.id);
  let host = pick.url;
  try {
    host = new URL(pick.url).hostname.replace(/^www\./, "");
  } catch {
    /* shown as typed */
  }

  return (
    <>
      <WidgetCard span={span} cardRef={ref} onClick={(): void => toggle()} title={error ?? `${pick.name || host} (Shift+click to switch)`} fit="icon" className="cursor-pointer">
        <div
          className="flex w-full min-w-0 items-center gap-2"
          onClickCapture={(e) => {
            if (e.shiftKey && links.length > 1) {
              e.stopPropagation();
              setChooser((c) => !c);
            }
          }}
        >
          <div
            className="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[7px] text-[12px] font-bold text-white"
            style={{ background: `linear-gradient(135deg, hsl(${h} 70% 55%), hsl(${(h + 40) % 360} 70% 42%))` }}
          >
            {monogram(pick)}
          </div>
          {span !== "1x1" && <Lines top={pick.name || host} bottom={error ? <span style={{ color: "var(--lb-red)" }}>{error}</span> : host} />}
          {span !== "1x1" && links.length > 1 && (
            <button
              aria-label="Switch web panel"
              className="lb-icon-btn h-5 w-5 shrink-0"
              onClick={(e) => {
                e.stopPropagation();
                setChooser((c) => !c);
              }}
            >
              <ChevronDown size={12} />
            </button>
          )}
        </div>
      </WidgetCard>
      <Popover anchor={ref} open={chooser} onClose={() => setChooser(false)} width={240} testId="panel-chooser">
        <FlyoutHeader title="Web panels" />
        <List>
          {links.map((l) => (
            <Row
              key={l.id}
              onClick={() => {
                setPick(l.id);
                setChooser(false);
              }}
            >
              <span className="min-w-0 flex-1 truncate text-[12.5px]">{l.name || l.url}</span>
              {l.id === pick.id && <Check size={13} style={{ color: "var(--lb-accent)" }} />}
            </Row>
          ))}
        </List>
      </Popover>
    </>
  );
}
