// When a file changed in two places the syncfit tile calls for attention, and when it only lists it. Pure.
// Two old conflicts from a laptop long gone kept the tile orange with a « ! », which read as an error (Richard, 2026-12-28).

/** Older than this it is no news: both copies have been there all along. */
export const NEWS_DAYS = 7;

/** When a conflict copy was made, from its name (local time); NaN: no date in it. */
export function conflictTime(path: string): number {
  const m = /\.sync-conflict-(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)/.exec(path);
  return m ? new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]).getTime() : NaN;
}

/** The ones he has not seen yet in the flyout, and that are recent. */
export function newConflicts<T extends { folder: string; path: string }>(items: readonly T[], seen: readonly string[], nowMs: number): T[] {
  return items.filter((c) => !seen.includes(`${c.folder}|${c.path}`) && !(nowMs - conflictTime(c.path) > NEWS_DAYS * 86_400_000));
}
