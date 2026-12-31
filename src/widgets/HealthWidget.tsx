/**
 * « Health » (build 132): one small tile that stays dim while everything works and turns amber, with a count, when
 * something is wrong: Syncthing not answering, no sync device connected, sync errors, a sync stuck for 30 minutes,
 * low disk space. Click: the list. Devices that are offline because this PC is (no Wi-Fi, no internet, just woken) are
 * no trouble (build 224; Richard, 2026-12-22). While the syncfit tile is up, sync trouble shows there and not here
 * (build 231). See lib/health.ts and lib/syncHealth.ts.
 */
import { Activity, AlertTriangle, CheckCircle2, RefreshCw } from "lucide-react";
import { useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { lookNow, useHealth } from "../lib/syncHealth";
import { usePreview, useTelemetryDemand } from "../lib/hooks";
import type { WidgetProps } from "../types/lucent";

export function HealthWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const ref = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  useTelemetryDemand();
  const health = useHealth(!preview);
  const { starting: wait, offline: cutOff, checkedAt, syncShownElsewhere } = health;
  // Sync trouble is the syncfit tile's while that tile shows it: one icon for one thing.
  const issues = syncShownElsewhere ? health.issues.filter((i) => i.id === "disk") : health.issues;
  const starting = syncShownElsewhere ? null : wait;
  const offline = !syncShownElsewhere && cutOff;

  const bad = issues.length > 0;
  const title = bad ? `${issues.length} thing${issues.length === 1 ? "" : "s"} need attention: ${issues[0].title}` : `Health: ${starting ?? (offline ? "all good, sync waits for internet" : "all good")}`;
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
          if (!open) void lookNow();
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
            {starting ? <RefreshCw size={15} className="shrink-0" /> : <CheckCircle2 size={15} className="shrink-0" style={{ color: "var(--lb-green)" }} />} {starting ? `${starting}. Nothing to do.` : offline ? "All fine. No internet: sync goes on once you are connected." : syncShownElsewhere ? "This PC is fine. Sync is on the syncfit tile." : "Sync, devices and disk are fine."}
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
