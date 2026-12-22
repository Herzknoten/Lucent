// When a widget shows data that stopped updating (build 216): « as of 14:05 » instead of an old number that looks current.

import type { ProviderResult } from "../types/lucent";
import { formatTime, formatWeekdayShort, relativeDayWord } from "./format";

/** Weather changes slowly, and its last good answer is kept across restarts. */
const SLOW: Partial<Record<ProviderResult["id"], number>> = { weather: 90 };

/** "14:05" today, "Mon 14:05" on another day. */
export function clockOrDay(ms: number, now: number): string {
  const d = new Date(ms);
  return relativeDayWord(d, new Date(now)) === "today" ? formatTime(d) : `${formatWeekdayShort(d)} ${formatTime(d)}`;
}

/** Pure. The words for old data, or null while it is current: the service fails now and its last answer is older than
 *  two refreshes (at least 10 min), so one failed refresh marks nothing. */
export function staleLabel(r: Pick<ProviderResult, "id" | "status" | "data" | "dataAt">, pollMinutes: number, now: number): string | null {
  if (r.status !== "error" || !r.data) return null;
  if (!r.dataAt) return "old data";
  const limit = SLOW[r.id] ?? Math.max(10, 2 * pollMinutes);
  return now - r.dataAt > limit * 60_000 ? `as of ${clockOrDay(r.dataAt, now)}` : null;
}
