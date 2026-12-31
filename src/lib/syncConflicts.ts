// When a file changed in two places the syncfit tile calls for attention, and when it only lists it. Pure.
// Two old conflicts from a laptop long gone kept the tile orange with a « ! », which read as an error (Richard, 2026-12-28).

/** Older than this it is no news: both copies have been there all along. */
export const NEWS_DAYS = 7;

/** When a conflict copy was made, from its name (local time); NaN: no date in it. */
export function conflictTime(path: string): number {
  const m = /\.sync-conflict-(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)/.exec(path);
  return m ? new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]).getTime() : NaN;
}

/** What counts as seen from the start: OneDrive's copies (« name-COMPUTER.ext ») carry no date, so the ones that are there
 *  when this is first asked are taken as old. */
export const seenAtFirst = <T extends { folder: string; path: string }>(items: readonly T[]): string[] => items.filter((c) => Number.isNaN(conflictTime(c.path))).map((c) => `${c.folder}|${c.path}`);

/** The ones he has not seen yet in the flyout, and that are recent. `seen` null: nothing was noted yet. */
export function newConflicts<T extends { folder: string; path: string }>(items: readonly T[], seen: readonly string[] | null, nowMs: number): T[] {
  const known = seen ?? seenAtFirst(items);
  return items.filter((c) => !known.includes(`${c.folder}|${c.path}`) && !(nowMs - conflictTime(c.path) > NEWS_DAYS * 86_400_000));
}
