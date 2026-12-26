// Developer widgets: GitHub contribution heatmap + notifications, LeetCode, custom API counter.

import { BrandGlyph, ProviderState, WidgetCard } from "../components/ui";
import { useI18n } from "../i18n";
import { formatCount } from "../lib/format";
import { ipc } from "../lib/ipc";
import { usePreview, useProvider } from "../lib/hooks";
import type { GithubData, WidgetProps } from "../types/lucent";

const GREENS = ["var(--lb-track)", "#0E4429", "#006D32", "#26A641", "#39D353"];

function level(count: number, max: number): number {
  if (count <= 0) return 0;
  const q = count / Math.max(1, max);
  if (q > 0.75) return 4;
  if (q > 0.5) return 3;
  if (q > 0.25) return 2;
  return 1;
}

export function GithubWidget({ span }: WidgetProps) {
  const { t } = useI18n();
  const view = useProvider<GithubData>("github");
  const preview = usePreview();
  const glyph = <BrandGlyph id="github" size={22} />;
  if (!view.data) return <ProviderState span={span} providerId="github" glyph={glyph} name="GitHub" status={view.status} error={view.error} />;
  const d = view.data;
  const weeks = span === "3x1" ? d.weeks.slice(-48) : span === "2x1" ? d.weeks.slice(-26) : d.weeks.slice(-10);
  const max = Math.max(1, ...d.weeks.flat());
  return (
    <WidgetCard
      span={span}
      stale={view.stale}
      title={view.error ?? t("github.contributions", { count: formatCount(d.total) })}
      onClick={() => !preview && void ipc.openTarget(d.notifications > 0 ? "https://github.com/notifications" : `https://github.com/${d.login}`)}
    >
      <div className="flex h-full w-full items-center gap-2">
        <div className="relative shrink-0">
          {glyph}
          {d.notifications > 0 && (
            <span
              className="absolute -end-1.5 -top-1.5 min-w-[15px] rounded-full px-1 text-center font-bold text-white"
              style={{ background: "var(--lb-accent)", fontSize: 9, lineHeight: "15px" }}
            >
              {d.notificationsMore ? "50+" : d.notifications}
            </span>
          )}
        </div>
        <div className="grid h-[calc(100%-8px)] min-w-0 flex-1 grid-flow-col gap-[1.5px]" style={{ gridTemplateRows: "repeat(7, 1fr)" }}>
          {weeks.flatMap((week, w) =>
            Array.from({ length: 7 }, (_, day) => {
              const count = week[day] ?? 0;
              return (
                <div
                  key={`${w}-${day}`}
                  className="aspect-square rounded-[1.5px]"
                  style={{ background: week[day] === undefined ? "transparent" : GREENS[level(count, max)] }}
                />
              );
            }),
          )}
        </div>
      </div>
    </WidgetCard>
  );
}
