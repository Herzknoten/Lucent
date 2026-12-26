// Gmail unread + today delta; X, YouTube and Instagram follower / subscriber counters.

import { BrandGlyph, ProviderState, WidgetCard } from "../components/ui";
import { useI18n } from "../i18n";
import { formatCount, formatSigned } from "../lib/format";
import { ipc } from "../lib/ipc";
import { usePreview, useProvider } from "../lib/hooks";
import type { GmailData, WidgetProps } from "../types/lucent";

export function GmailWidget({ span }: WidgetProps) {
  const { t } = useI18n();
  const view = useProvider<GmailData>("gmail");
  const preview = usePreview();
  const glyph = <BrandGlyph id="gmail" size={22} />;
  if (!view.data) return <ProviderState span={span} providerId="gmail" glyph={glyph} name="Gmail" status={view.status} error={view.error} />;
  const d = view.data;
  return (
    <WidgetCard span={span} stale={view.stale} title={view.error ?? d.account} onClick={() => !preview && void ipc.openTarget("https://mail.google.com/mail/u/0/#inbox")}>
      <div className="flex min-w-0 items-center gap-2">
        <div className="relative shrink-0">
          {glyph}
          {d.unread > 0 && span === "1x1" && (
            <span
              className="absolute -end-1.5 -top-1.5 min-w-[15px] rounded-full px-1 text-center font-bold text-white"
              style={{ background: "var(--lb-red)", fontSize: 9, lineHeight: "15px" }}
            >
              {d.unread > 99 ? "99+" : d.unread}
            </span>
          )}
        </div>
        {span !== "1x1" ? (
          <div className="min-w-0 leading-tight">
            <div className="truncate font-semibold">
              <span className="tabular-nums">{formatCount(d.unread)}</span> {t("gmail.unread")}
            </div>
            <div className="truncate lb-muted tabular-nums" style={{ fontSize: "var(--lb-small)" }}>
              {t("social.today", { delta: formatSigned(d.today) })}
            </div>
          </div>
        ) : (
          <div className="font-semibold tabular-nums" style={{ fontSize: "var(--lb-large)" }}>
            {formatCount(d.unread)}
          </div>
        )}
      </div>
    </WidgetCard>
  );
}
