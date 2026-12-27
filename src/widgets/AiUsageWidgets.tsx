// AI usage-limit trackers: Claude (Session / Weekly / Opus), ChatGPT, Gemini (Pro / Flash),
// Grok, DeepSeek, GLM. Tiles show slim green bars (amber / red near the limit) with reset times;
// clicking opens the telemetry flyout: every tier, this window's burn-rate chart with the
// projection to 100 %, the plan, and a Refresh that re-reads the provider at once.

import { AlertTriangle, RefreshCw, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { BrandGlyph, Popover, ProgressBar, ProviderState, RangePicker, rangeStart, WidgetCard, usageColor, useBarZone } from "../components/ui";
import { useI18n, type I18n } from "../i18n";
import { formatMoney, formatPercent, formatResetIn, formatTime, formatWeekdayShort, relativeDayWord } from "../lib/format";
import { ipc } from "../lib/ipc";
import { GRAPH_RANGES, type GraphRange, useGraphRange, useLocalState, useNow, usePreview, useProvider, useSettings } from "../lib/hooks";
import { clockOrDay } from "../lib/stale";
import { barTiers, smallTier } from "../lib/usageRows";
import { aiAlertLevel } from "../engine/AutomationEngine";
import type { AiUsageData, ProviderId, UsageTier, WidgetProps } from "../types/lucent";

const GREEN = "#22C55E";
const CORAL = "#EF4444";

/** True when usage is running ahead of the elapsed share of the window by ≥15 points. */
export function aheadOfPace(tier: UsageTier, now: number): boolean {
  if (!tier.windowSeconds || !tier.resetsAt || tier.percent < 40) return false;
  const remaining = (new Date(tier.resetsAt).getTime() - now) / 1000;
  const elapsed = 1 - remaining / tier.windowSeconds;
  if (elapsed <= 0 || elapsed > 1) return false;
  return tier.percent - elapsed * 100 >= 15;
}

interface Projection {
  start: number;
  end: number;
  /** % per ms since the window opened. */
  pace: number;
  /** When the tier hits 100 % at this pace, if that is before the reset. */
  outAt: number | null;
}

/** Straight-line burn since the window opened (usage is 0 % at every reset). */
export function projection(tier: UsageTier, now: number): Projection | null {
  if (!tier.resetsAt || !tier.windowSeconds) return null;
  const end = Date.parse(tier.resetsAt);
  const start = end - tier.windowSeconds * 1000;
  if (!(now > start && now < end)) return null;
  const pace = tier.percent / (now - start);
  const outAt = pace > 0 ? now + (100 - tier.percent) / pace : null;
  return { start, end, pace, outAt: outAt !== null && outAt < end ? outAt : null };
}

/** Pure. When this limit runs out, if that is before it resets (build 216). Not below 40 % (a window's first minutes
 *  project anything), nor once it is used up: then the reset time is what matters. */
export function runsOutAt(tier: UsageTier, now: number): number | null {
  if (tier.percent < 40 || tier.percent >= 100) return null;
  return projection(tier, now)?.outAt ?? null;
}

const when = (ms: number) => `${formatWeekdayShort(new Date(ms))} ${formatTime(new Date(ms))}`;

function resetLabel(tier: UsageTier, now: number, long: boolean, i18n: I18n): string {
  if (!tier.resetsAt) return "";
  if (!long) return formatResetIn(tier.resetsAt, now);
  const d = new Date(tier.resetsAt);
  const hours = (d.getTime() - now) / 3_600_000;
  if (hours < 24) return i18n.t("ai.resetIn", { time: formatResetIn(tier.resetsAt, now) });
  return when(d.getTime());
}

/** Pure. The limits the graph can show: those with the longest window, the overall weekly one first. Fable's lasts a week
 *  too and stands before it in the list, so the graph followed Fable (Richard, 2026-12-25: « the graph should show the
 *  weekly usage, not the Fable usage. It should be able to show both »). */
export function graphTiers(tiers: UsageTier[]): UsageTier[] {
  // One per key: the switch and the history go by it, and GLM can name two limits alike.
  const dated = tiers.filter((t, i) => t.windowSeconds && t.resetsAt && tiers.findIndex((o) => o.key === t.key) === i);
  const longest = Math.max(0, ...dated.map((t) => t.windowSeconds ?? 0));
  const first = (t: UsageTier) => (t.key === "seven_day" ? 0 : 1);
  return dated.filter((t) => t.windowSeconds === longest).sort((a, b) => first(a) - first(b)).slice(0, LINES.length);
}

// ------------------------------------------------------------ usage history (for the chart)

type Sample = [number, number];
/** One colour per limit, the same whether it is shown alone or with the others. */
const LINES = [GREEN, "#3B82F6", "#A855F7"];
const RANGE_MS: Record<GraphRange, number> = { minute: 60_000, hour: 3_600_000, day: 86_400_000, week: 7 * 86_400_000, month: 30 * 86_400_000 };

/** `first`: the provider's first limit reads the older key, which held one limit without naming it. */
function readHistory(id: ProviderId, tier: string, first: boolean): Sample[] {
  try {
    const raw = window.localStorage.getItem(`wg-ai-burn-${id}-${tier}`) ?? (first ? window.localStorage.getItem(`wg-ai-burn-${id}`) : null);
    return raw ? (JSON.parse(raw) as Sample[]) : [];
  } catch {
    return [];
  }
}

/** One sample per ≥10 min (or on any change), kept for the current window only. */
function recordHistory(id: ProviderId, tier: UsageTier, first: boolean, now: number): void {
  const p = projection(tier, now);
  if (!p) return;
  const list = readHistory(id, tier.key, first).filter(([t]) => t > p.start && t <= now);
  const last = list[list.length - 1];
  if (last && now - last[0] < 600_000 && last[1] === tier.percent) return;
  list.push([now, tier.percent]);
  try {
    window.localStorage.setItem(`wg-ai-burn-${id}-${tier.key}`, JSON.stringify(list.slice(-400)));
  } catch {
    // Storage unavailable: the chart falls back to the straight line.
  }
}

/** What Herzbar's store holds for these limits (history.rs has every Claude limit for a month; other providers: nothing). */
function useStoredUsage(id: ProviderId, keys: string, range: GraphRange): Record<string, Sample[]> {
  const preview = usePreview();
  const [stored, setStored] = useState<{ of: string; rows: Record<string, Sample[]> } | null>(null);
  const of = `${id} ${range} ${keys}`;
  useEffect(() => {
    if (preview || !keys) return;
    let alive = true;
    const load = () =>
      Promise.all(keys.split(",").map(async (key) => [key, await ipc.metricHistory(`usage.${id}.${key}`, range)] as const))
        .then((rows) => alive && setStored({ of, rows: Object.fromEntries(rows) }))
        .catch(() => undefined);
    void load();
    const timer = window.setInterval(load, 300_000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [id, keys, range, preview, of]);
  return stored?.of === of ? stored.rows : {};
}

interface Line {
  tier: UsageTier;
  color: string;
  samples: Sample[];
}

/** One or more limits on one time axis. « Now »: from the window's start to its reset, dashed where each is heading;
 *  the other ranges: what was used until now. */
function UsageChart({ id, lines, range, now }: { id: ProviderId; lines: Line[]; range: GraphRange; now: number }) {
  const { t, td } = useI18n();
  const live = range === "minute";
  const shown = lines.flatMap((l) => {
    const p = projection(l.tier, now);
    return live && !p ? [] : [{ ...l, p }];
  });
  if (shown.length === 0) return null;
  const from = live ? Math.min(...shown.map((l) => l.p!.start)) : now - RANGE_MS[range];
  const to = live ? Math.max(...shown.map((l) => l.p!.end)) : now;
  const W = 300;
  const H = 104;
  const x = (ms: number) => ((ms - from) / (to - from)) * W;
  const y = (pct: number) => H - (Math.min(100, Math.max(0, pct)) / 100) * (H - 8);
  const name = (tier: UsageTier) => td(`tier.${tier.key}`, tier.label);
  const drawn = shown.map((l) => {
    const start = live ? l.p!.start : from;
    const past = l.samples.filter(([ts]) => ts > start && ts < now);
    const points: Sample[] = [...(live ? [[start, 0] as Sample] : []), ...past, [now, l.tier.percent]];
    const path = points.map(([ts, pct], i) => `${i ? "L" : "M"}${x(ts).toFixed(1)},${y(pct).toFixed(1)}`).join(" ");
    const summary = !live || !l.p ? "" : l.p.outAt ? t("ai.outByPace", { when: when(l.p.outAt) }) : t("ai.safePace", { when: when(l.p.end) });
    return { ...l, path, startX: x(points[0][0]), summary };
  });
  const single = drawn.length === 1 ? drawn[0] : null;
  return (
    <div className="flex flex-col gap-1" data-testid="usage-chart">
      <svg viewBox={`0 0 ${W} ${H}`} width="100%" height={H} role="img" aria-label={drawn.map((l) => `${name(l.tier)} ${formatPercent(l.tier.percent)}${l.summary ? ` · ${l.summary}` : ""}`).join(", ")} style={{ overflow: "visible" }}>
        <defs>
          <linearGradient id={`burn-${id}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={drawn[0].color} stopOpacity={0.32} />
            <stop offset="100%" stopColor={drawn[0].color} stopOpacity={0} />
          </linearGradient>
        </defs>
        <line x1={0} x2={W} y1={y(100)} y2={y(100)} stroke="var(--lb-faint)" strokeWidth={1} strokeDasharray="2 4" />
        <text x={W} y={y(100) - 3} textAnchor="end" fontSize={9} fill="var(--lb-faint)">100% = the whole limit</text>
        <text x={0} y={y(100) - 3} fontSize={9} fill="var(--lb-faint)">{single ? `${name(single.tier)} limit, % used` : "% used of each limit"}</text>
        {/* The scale (build 181): half and nothing, so the curve's height reads as a number. */}
        <line x1={0} x2={W} y1={y(50)} y2={y(50)} stroke="var(--lb-track)" strokeWidth={1} />
        <text x={W} y={y(50) - 3} textAnchor="end" fontSize={9} fill="var(--lb-faint)">50%</text>
        <line x1={0} x2={W} y1={y(0) - 0.5} y2={y(0) - 0.5} stroke="var(--lb-track)" strokeWidth={1} />
        <text x={W} y={y(0) - 3} textAnchor="end" fontSize={9} fill="var(--lb-faint)">0%</text>
        {single && <path d={`${single.path} L${x(now).toFixed(1)},${H} L${single.startX.toFixed(1)},${H} Z`} fill={`url(#burn-${id})`} />}
        {/* The first limit last, on top. */}
        {[...drawn].reverse().map((l) => {
          const endPct = !l.p ? 0 : l.p.outAt ? 100 : l.tier.percent + l.p.pace * (l.p.end - now);
          return (
            <g key={l.tier.key} data-line={l.tier.key}>
              <path d={l.path} fill="none" stroke={l.color} strokeWidth={2.2} strokeLinejoin="round" strokeLinecap="round" />
              {live && l.p && (
                <path d={`M${x(now).toFixed(1)},${y(l.tier.percent).toFixed(1)} L${x(l.p.outAt ?? l.p.end).toFixed(1)},${y(endPct).toFixed(1)}`} fill="none" stroke={l.p.outAt ? CORAL : single ? "var(--lb-muted)" : l.color} strokeOpacity={single || l.p.outAt ? 1 : 0.7} strokeWidth={2} strokeDasharray="4 4" strokeLinecap="round" />
              )}
              <circle cx={x(now)} cy={y(l.tier.percent)} r={8} fill={l.color} opacity={0.22} />
              <circle cx={x(now)} cy={y(l.tier.percent)} r={3.6} fill={l.color} />
            </g>
          );
        })}
      </svg>
      {(single || !live) && (
        <div className="flex items-baseline gap-2 text-[11px]">
          <span className="shrink-0 tabular-nums lb-faint">{live ? when(from) : rangeStart(range)}</span>
          <span className="min-w-0 flex-1 truncate text-end" style={{ color: single?.p?.outAt && live ? CORAL : "var(--lb-muted)" }}>{live ? single?.summary : "now"}</span>
        </div>
      )}
      {!single &&
        drawn.map((l) => (
          <div key={l.tier.key} className="flex items-center gap-1.5 text-[11px]">
            <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: l.color }} />
            <span className="shrink-0 font-semibold">{name(l.tier)}</span>
            <span className="min-w-0 flex-1 truncate text-end" style={{ color: l.p?.outAt && live ? CORAL : "var(--lb-muted)" }}>{live ? l.summary : formatPercent(l.tier.percent)}</span>
          </div>
        ))}
    </div>
  );
}

// ------------------------------------------------------------ tile

/** "1h 59m" → "2h", "2d 23h" → "3d": the reset time to one unit, for the tile that also carries Codex. */
export function coarseReset(label: string): string {
  const m = /^(\d+)([dh])\s+(\d+)([hm])$/.exec(label.trim());
  if (!m) return label;
  const up = m[2] === "d" ? Number(m[3]) >= 12 : Number(m[3]) >= 30;
  return `${Number(m[1]) + (up ? 1 : 0)}${m[2]}`;
}

const runOutNote = (tier: UsageTier, outAt: number, now: number, label: string) =>
  `At this pace the ${label} limit runs out ${clockOrDay(outAt, now)}${tier.resetsAt ? `; it resets ${clockOrDay(Date.parse(tier.resetsAt), now)}` : ""}`;

/** On the bar a run-out on another day keeps to the weekday: with the time it pushed the percentage out of the row. */
function timeOrDay(ms: number, now: number): string {
  const d = new Date(ms);
  return relativeDayWord(d, new Date(now)) === "today" ? formatTime(d) : formatWeekdayShort(d);
}

function TierRow(props: { tier: UsageTier; now: number; long: boolean; balance?: string; bare?: boolean; tile?: boolean }) {
  const { tier, now, long, balance, bare, tile } = props;
  const i18n = useI18n();
  // Tier labels arrive from the backend in English; known tiers are localized by key.
  const label = i18n.td(`tier.${tier.key}`, tier.label);
  const pace = aheadOfPace(tier, now);
  const full = balance ?? resetLabel(tier, now, long, i18n);
  const reset = bare && full && !balance ? coarseReset(full) : full;
  const outAt = balance ? null : runsOutAt(tier, now);
  const out = outAt === null ? null : tile ? timeOrDay(outAt, now) : clockOrDay(outAt, now);
  return (
    <div className={`flex min-w-0 items-center ${bare ? "gap-1" : "gap-1.5"}`} style={{ fontSize: "var(--lb-small)", lineHeight: 1.1 }}>
      {/* With Codex beside it (bare) nothing has a fixed width: on the compact bar the fixed columns pushed the
          percentage into the Codex label (build 180). The label gives way first. */}
      <span className={`truncate lb-muted ${bare ? "min-w-0 flex-1 pe-1" : "w-[44px] shrink-0"}`}>{label}</span>
      {bare ? null : <ProgressBar value={tier.percent} color={usageColor(tier.percent, `var(--lb-usage-ok, ${GREEN})`)} height={4} className="min-w-[14px] flex-1" />}
      {pace && !(tile && out) && (
        <span className="shrink-0" title={i18n.t("ai.pace")}>
          <AlertTriangle size={9} style={{ color: "var(--lb-amber)" }} />
        </span>
      )}
      {out ? (
        <span className="shrink-0 whitespace-nowrap font-semibold tabular-nums" style={{ color: "var(--lb-amber)" }} title={runOutNote(tier, outAt!, now, label)} data-testid="tier-out">
          out {out}
        </span>
      ) : (
        reset && <span className="shrink-0 tabular-nums lb-faint">{reset}</span>
      )}
      <span className={`shrink-0 whitespace-nowrap text-end font-bold tabular-nums ${bare ? "" : "w-[32px]"}`}>{formatPercent(tier.percent)}</span>
    </div>
  );
}

// ------------------------------------------------------------ flyout

function UsageDetail({ id, name, data, now, onClose }: { id: ProviderId; name: string; data: AiUsageData; now: number; onClose: () => void }) {
  const i18n = useI18n();
  const { t, td } = i18n;
  const [busy, setBusy] = useState(false);
  const limits = graphTiers(data.tiers);
  // Which limits the graph shows: one by its key, or "all". Nothing picked yet, or a limit that is gone: the first.
  const [pick, setPick] = useLocalState(`lucent.usage-graph.${id}`, "");
  const picked = pick === "all" ? limits : limits.filter((l) => l.key === pick);
  const graph = picked.length > 0 ? picked : limits.slice(0, 1);
  const [range, setRange] = useGraphRange(`usage.${id}`);
  // « Now » is the window so far: the stored week.
  const stored = useStoredUsage(id, limits.map((l) => l.key).join(","), range === "minute" ? "week" : range);
  const lines = graph.map((tier): Line => {
    const at = limits.indexOf(tier);
    const rows = stored[tier.key] ?? [];
    // Claude is in the store alone: its old local list held Fable, and would flash as Weekly until the store answers.
    return { tier, color: LINES[at], samples: rows.length > 0 || range !== "minute" || id === "claude" ? rows : readHistory(id, tier.key, at === 0) };
  });
  const refresh = () => {
    setBusy(true);
    void ipc.refreshProvider(id).catch(() => undefined).finally(() => setBusy(false));
  };
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-2">
        <BrandGlyph id={id} size={26} />
        <span className="text-[14px] font-bold">{name}</span>
        {data.plan && (
          <span className="rounded-full px-2 py-0.5 text-[11px] font-semibold capitalize" style={{ background: "var(--lb-card-hover)" }}>
            {data.plan}
          </span>
        )}
        <span className="flex-1" />
        <button className="lb-icon-btn h-7 w-7" aria-label={t("common.close")} onClick={onClose}>
          <X size={15} strokeWidth={2.4} />
        </button>
      </div>

      <section className="flex flex-col gap-2.5">
        <h4 className="m-0 text-[10.5px] font-semibold uppercase tracking-[0.08em] lb-faint">{t("ai.section.usage")}</h4>
        {data.tiers.map((tier) => {
          const p = projection(tier, now);
          const balance = tier.key === "credits" && data.balance !== undefined ? t("ai.left", { amount: formatMoney(data.balance, data.currency ?? "USD") }) : null;
          const note = balance ?? (p?.outAt ? t("ai.outBy", { when: when(p.outAt) }) : tier.resetsAt ? t("ai.resets", { when: resetLabel(tier, now, true, i18n) }) : "");
          return (
            <div key={tier.key} className="flex flex-col gap-1">
              <div className="flex items-baseline gap-2 text-[12.5px]">
                <span className="font-semibold">{td(`tier.${tier.key}`, tier.label)}</span>
                <span className="min-w-0 flex-1 truncate text-end text-[11.5px]" style={{ color: p?.outAt ? "var(--lb-amber)" : "var(--lb-muted)" }}>
                  {note}
                </span>
                <span className="w-[38px] shrink-0 text-end font-bold tabular-nums">{formatPercent(tier.percent)}</span>
              </div>
              <ProgressBar value={tier.percent} color={usageColor(tier.percent, GREEN)} height={6} />
            </div>
          );
        })}
      </section>

      {graph.length > 0 && (
        <section className="flex flex-col gap-2 rounded-lg p-2.5" style={{ background: "var(--lb-card)" }}>
          <div className="flex items-center justify-between gap-2">
            <h4 className="m-0 text-[10.5px] font-semibold uppercase tracking-[0.08em] lb-faint">
              {range === "minute" ? ((graph[0].windowSeconds ?? 0) >= 6 * 86_400 ? t("ai.section.week") : t("ai.section.window")) : (GRAPH_RANGES.find((r) => r.value === range)?.caption ?? "")}
            </h4>
            {/* « Now »: this limit's window and where it is heading; 1d / 1w / 1mo: its percent over that time (history.rs). */}
            <RangePicker value={range} onChange={setRange} ranges={["minute", "day", "week", "month"]} labels={{ minute: "Now" }} testId="usage-range" />
          </div>
          {limits.length > 1 && (
            <div className="flex gap-[2px] rounded-[6px] p-[2px]" style={{ background: "var(--lb-track)" }} role="radiogroup" aria-label="Limits on the graph" data-testid="usage-limits">
              {[...limits.map((l) => ({ key: l.key, label: td(`tier.${l.key}`, l.label) })), { key: "all", label: limits.length === 2 ? "Both" : "All" }].map((o, i) => {
                const on = o.key === (graph.length > 1 ? "all" : graph[0].key);
                return (
                  <button
                    key={o.key}
                    role="radio"
                    aria-checked={on}
                    className="lb-focus flex h-[20px] min-w-0 flex-1 items-center justify-center gap-1 rounded-[4px] border-none px-1 text-[11px] font-semibold"
                    style={{ background: on ? "var(--lb-card)" : "transparent", color: "var(--lb-text)", opacity: on ? 1 : 0.7, boxShadow: on ? "0 1px 2px rgb(0 0 0 / 0.15)" : undefined }}
                    onClick={() => setPick(o.key)}
                  >
                    {o.key !== "all" && <span className="h-1.5 w-1.5 shrink-0 rounded-full" style={{ background: LINES[i] }} />}
                    <span className="min-w-0 truncate">{o.label}</span>
                  </button>
                );
              })}
            </div>
          )}
          {range === "minute" || lines.some((l) => l.samples.length > 1) ? (
            <UsageChart id={id} lines={lines} range={range} now={now} />
          ) : (
            <div className="py-3 text-center text-[11.5px] lb-muted">Collecting: this fills in as Herzbar records usage.</div>
          )}
        </section>
      )}

      <section className="flex items-center gap-2">
        <div className="min-w-0 flex-1">
          {/* Claude's usage endpoint does not name the plan: no « Plan not reported » line, just the source and Refresh. */}
          {data.plan && (
            <>
              <h4 className="m-0 text-[10.5px] font-semibold uppercase tracking-[0.08em] lb-faint">{t("ai.section.subscription")}</h4>
              <div className="truncate text-[12.5px] font-semibold capitalize">{data.plan}</div>
            </>
          )}
          <div className="text-[11px] lb-faint">{t("ai.sourceCaption", { name })}</div>
        </div>
        <button
          className="lb-focus flex shrink-0 items-center gap-1.5 rounded-full border-none px-3 py-1.5 text-[12px] font-semibold"
          style={{ background: "var(--lb-card-hover)", color: "var(--lb-text)" }}
          disabled={busy}
          onClick={refresh}
        >
          <RefreshCw size={12} strokeWidth={2.6} className={busy ? "animate-spin" : ""} />
          {t("ai.refresh")}
        </button>
      </section>
    </div>
  );
}

/** Codex as a pick for the smallest tile (`LayoutItem.small`): its fullest limit. */
export const CODEX = "codex";

function AiUsageWidget(props: WidgetProps & { providerId: ProviderId; name: string }) {
  const { instance, span, providerId, name } = props;
  const { t, td } = useI18n();
  const view = useProvider<AiUsageData>(providerId);
  const settings = useSettings();
  const preview = usePreview();
  const now = useNow(60_000); // minute-level reset countdowns; aligned ticks
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement | null>(null);
  const zone = useBarZone();
  // Full-bar middle zone: an 18 px mark, the size of every middle glyph (CPU, weather, music).
  const glyph = <BrandGlyph id={providerId} size={zone === 2 ? 18 : span === "1x1" ? 26 : 24} />;
  const data = view.data;
  // Codex's limits (from the dev host) ride on the Claude tile instead of taking a tile of their own
  // (Richard, 2026-12-16: « combine that into the claude usage so it takes up less space »).
  const codexView = useProvider<AiUsageData>("chatgpt");
  const codex = providerId === "claude" && !codexView.isSample && codexView.data?.provider === "Codex" ? codexView.data : null;

  useEffect(() => {
    // Claude's limits are all in Herzbar's own store (history.rs).
    if (!data || view.isSample || providerId === "claude") return;
    graphTiers(data.tiers).forEach((tier, i) => recordHistory(providerId, tier, i === 0, Date.now()));
  }, [data, providerId, view.isSample]);

  if (!data) {
    return <ProviderState span={span} providerId={providerId} glyph={glyph} name={name} status={view.status} error={view.error} />;
  }
  const codexTop = codex ? [...codex.tiers].sort((a, b) => b.percent - a.percent)[0] : undefined;
  const peak = Math.max(0, ...data.tiers.map((tier) => tier.percent), codexTop?.percent ?? 0);
  const alert = aiAlertLevel(peak, settings?.automations.aiLimitWarning);
  const balance =
    data.balance === undefined || data.budget === undefined
      ? undefined
      : // The word only fits on the wide card; the amount alone is unambiguous next to the bar.
        span === "3x1"
        ? t("ai.left", { amount: formatMoney(data.balance, data.currency ?? "USD") })
        : formatMoney(data.balance, data.currency ?? "USD");
  const toggle = () => !preview && setOpen((o) => !o);
  // The two picked in the right-click menu first.
  const limits = barTiers(data.tiers, instance.rows);
  const outNotes = data.tiers.flatMap((tier) => {
    const outAt = runsOutAt(tier, now);
    return outAt === null ? [] : [runOutNote(tier, outAt, now, td(`tier.${tier.key}`, tier.label))];
  });

  let body;
  // With Codex beside it the tile is as wide as its text, not a fixed two units: the label sat far from its
  // numbers (build 198; Richard, 2026-12-20: « a lot of white space between fable the text and then the days
  // expiration and percentage thats a waste »).
  // The smallest tile too: « out Sun » was cut off in a fixed unit. And the widest with two columns beside the rows, never
  // narrower than its three units: on the small bars the percentages ran into the columns.
  // Two rows are what the bar's height holds: a third limit stands beside them, as Codex does.
  const beside = [
    ...(span === "3x1" ? limits.slice(2, 3).map((tier) => ({ key: tier.key, name: td(`tier.${tier.key}`, tier.label), title: tier.label, percent: tier.percent })) : []),
    ...(codexTop ? [{ key: "codex", name: "Codex", title: `Codex ${codexTop.label}`, percent: codexTop.percent }] : []),
  ];
  const wide = span === "3x1" && beside.length === 2;
  const hug = span === "1x1" || wide || (span === "2x1" && !!codex && codex.tiers.length > 0);
  if (span === "1x1") {
    const top = smallTier(data.tiers, instance.rows, instance.small, codexTop && { ...codexTop, key: CODEX, label: "Codex" });
    const outAt = top ? runsOutAt(top, now) : null;
    body = (
      <div className="flex w-full items-center gap-1">
        {glyph}
        <div className="min-w-0 flex-1 leading-tight">
          <div className="font-bold tabular-nums" style={{ fontSize: "var(--lb-large)", color: top ? usageColor(top.percent, "var(--lb-text)") : undefined }}>
            {top ? formatPercent(top.percent) : "–"}
          </div>
          <div className={`truncate ${outAt ? "font-semibold" : "lb-muted"}`} style={{ fontSize: "var(--lb-small)", color: outAt ? "var(--lb-amber)" : undefined }}>
            {view.stale ?? (outAt ? `out ${timeOrDay(outAt, now)}` : top ? td(`tier.${top.key}`, top.label) : name)}
          </div>
        </div>
      </div>
    );
  } else {
    const tiers = limits.slice(0, 2);
    // The 2-wide tile has no room for the mark, the bars and a Codex column: the mark and bars go.
    const tight = !!codexTop && span !== "3x1";
    // Two columns beside the rows need the mark's room too.
    const mark = !tight && beside.length < 2;
    body = (
      <div
        className={`flex w-full items-center ${wide ? "" : "min-w-0"} ${tight ? "gap-1.5" : "gap-2"}`}
        style={wide ? { minWidth: "calc(var(--lb-unit) * 3 + var(--lb-gap) * 2 - 16px)" } : undefined}
      >
        {mark && glyph}
        <div className="flex min-w-0 flex-1 flex-col justify-center gap-[3px]">
          {tiers.length < 2 && (
            <div className="flex items-baseline gap-1 truncate font-semibold" style={{ fontSize: "var(--lb-small)", lineHeight: 1.1 }}>
              {data.provider || name}
              {data.plan && <span className="lb-faint font-normal capitalize">{data.plan}</span>}
            </div>
          )}
          {tiers.map((tier) => (
            <TierRow key={tier.key} tier={tier} now={now} long={span === "3x1"} balance={tier.key === "credits" ? balance : undefined} bare={tight} tile />
          ))}
        </div>
        {beside.map((b) => (
          <div
            key={b.key}
            className="flex shrink-0 flex-col items-end justify-center gap-[3px] border-l pl-1.5"
            style={{ borderColor: "rgba(128,128,128,0.35)", fontSize: "var(--lb-small)", lineHeight: 1.1 }}
            title={b.title}
            data-testid={b.key === "codex" ? "claude-codex" : undefined}
          >
            <span className="max-w-[72px] truncate lb-muted">{b.name}</span>
            <span className="font-bold tabular-nums" style={{ color: usageColor(b.percent, "var(--lb-text)") }}>
              {formatPercent(b.percent)}
            </span>
          </div>
        ))}
      </div>
    );
  }

  return (
    <>
      <WidgetCard span={span} cardRef={ref} alert={alert} stale={view.stale} title={[view.error ?? t("ai.usage", { name }), ...outNotes].join("\n")} onClick={toggle} hug={hug}>
        {body}
      </WidgetCard>
      <Popover anchor={ref} open={open} onClose={() => setOpen(false)} width={340} testId={`ai-popover-${providerId}`}>
        <UsageDetail id={providerId} name={data.provider || name} data={data} now={now} onClose={() => setOpen(false)} />
        {codex && (
          <div className="mt-3 flex flex-col gap-2 border-t pt-3" style={{ borderColor: "var(--lb-card-border, rgba(255,255,255,0.16))" }}>
            <div className="flex items-center gap-2">
              <BrandGlyph id="chatgpt" size={18} />
              <span className="text-[13px] font-bold">Codex</span>
              {codex.plan && <span className="text-[11px] capitalize lb-faint">{codex.plan}</span>}
            </div>
            {codex.tiers.map((tier) => (
              <TierRow key={tier.key} tier={tier} now={now} long />
            ))}
          </div>
        )}
      </Popover>
    </>
  );
}

export const ClaudeWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="claude" name="Claude" />;
export const ChatGptWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="chatgpt" name="ChatGPT" />;
export const GeminiWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="gemini" name="Gemini" />;
export const GrokWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="grok" name="Grok" />;
export const DeepSeekWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="deepseek" name="DeepSeek" />;
export const GlmWidget = (p: WidgetProps) => <AiUsageWidget {...p} providerId="glm" name="GLM" />;
