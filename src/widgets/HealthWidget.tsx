/**
 * « Health » (build 132): one small tile that stays dim while everything works and turns amber, with a count, when
 * something is wrong: Syncthing not answering, no sync device connected, sync errors, a sync stuck for 30 minutes,
 * low disk space. Click: the list. See lib/health.ts.
 */
import { Activity, AlertTriangle, CheckCircle2, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { confirmed, healthIssues, nextCheckMs, startingUp, trackStalls, type HealthIssue } from "../lib/health";
import { errorMessage, ipc } from "../lib/ipc";
import { usePreview } from "../lib/hooks";
import type { WidgetProps } from "../types/lucent";

export function HealthWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const ref = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [issues, setIssues] = useState<HealthIssue[]>([]);
  const [starting, setStarting] = useState<string | null>(null);
  const [checkedAt, setCheckedAt] = useState<number | null>(null);
  const logged = useRef<string | null>(null);
  const seenErrors = useRef<string[]>([]);
  const stalls = useRef<Record<string, { pct: number; since: number }>>({});

  const check = async () => {
    const nowMs = Date.now();
    let syncError: string | null = null;
    const [sync, disk] = await Promise.all([
      ipc.syncthingOverview().catch((e) => ((syncError = errorMessage(e)), null)),
      ipc.diskFree().catch(() => null),
    ]);
    stalls.current = trackStalls(stalls.current, sync, nowMs);
    const stalledSince = Object.fromEntries(Object.entries(stalls.current).map(([id, s]) => [id, s.since]));
    const all = confirmed(healthIssues({ sync, syncError, disk, stalledSince, nowMs }), seenErrors.current);
    seenErrors.current = all.seen;
    const found = all.issues;
    const wait = startingUp({ sync, syncError });
    setIssues(found);
    setStarting(wait);
    // One log line per change of state, kinds only.
    const kinds = [...found.map((i) => i.id.split(":")[0]), ...(wait ? ["starting"] : [])];
    if (logged.current !== kinds.join()) {
      logged.current = kinds.join();
      void ipc.healthNote(kinds).catch(() => undefined);
    }
    setCheckedAt(nowMs);
    // A folder error seen for the first time is looked at again shortly before it counts.
    return { bad: found.length > 0 || all.pending, starting: wait !== null };
  };
  useEffect(() => {
    if (preview) return;
    let timer = 0;
    let gone = false;
    let badInARow = 0;
    const look = async () => {
      const { bad, starting } = await check().catch(() => ({ bad: false, starting: false }));
      if (gone) return;
      badInARow = bad ? badInARow + 1 : 0;
      timer = window.setTimeout(() => void look(), nextCheckMs(bad, badInARow, starting));
    };
    void look();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preview]);

  const bad = issues.length > 0;
  const title = bad ? `${issues.length} thing${issues.length === 1 ? "" : "s"} need attention: ${issues[0].title}` : `Health: ${starting ?? "all good"}`;
  return (
    <>
      <WidgetCard
        span={span}
        cardRef={ref}
        fit={bad ? "value" : "icon"}
        alert={bad ? "warn" : null}
        title={title}
        className="cursor-pointer"
        onClick={() => {
          if (preview) return;
          setOpen((o) => !o);
          if (!open) void check();
        }}
      >
        <div className="flex h-full w-full items-center justify-center gap-1.5" data-testid="health" data-bad={bad ? "" : undefined}>
          {bad ? <AlertTriangle size={16} strokeWidth={2.2} style={{ color: "var(--lb-amber)" }} /> : <Activity size={16} style={{ opacity: 0.55 }} />}
          {bad && <span className="text-[12px] font-semibold tabular-nums">{issues.length}</span>}
        </div>
      </WidgetCard>
      <Popover anchor={ref} open={open} onClose={() => setOpen(false)} width={300} testId="health-flyout">
        <div className="mb-1.5 px-1 text-[13px] font-semibold">Health</div>
        {!bad ? (
          <div className="flex items-center gap-2 px-1 py-2 text-[12px] lb-muted">
            {starting ? <RefreshCw size={15} /> : <CheckCircle2 size={15} style={{ color: "var(--lb-green)" }} />} {starting ? `${starting}. Nothing to do.` : "Sync, devices and disk are fine."}
          </div>
        ) : (
          issues.map((i) => (
            <div key={i.id} className="lb-row flex items-start gap-2.5 rounded-lg px-2 py-1.5" data-testid="health-issue">
              <AlertTriangle size={15} className="mt-0.5 shrink-0" style={{ color: "var(--lb-amber)" }} />
              <div className="min-w-0 flex-1">
                <div className="text-[12.5px] font-semibold">{i.title}</div>
                <div className="text-[11.5px] lb-muted">{i.detail}</div>
              </div>
            </div>
          ))
        )}
        {checkedAt && <div className="px-1 pt-1.5 text-[10.5px] lb-muted">Checked {new Date(checkedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}; again by itself{bad || starting ? " shortly" : " in 5 minutes"}.</div>}
      </Popover>
    </>
  );
}
