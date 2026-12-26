// Which usage limits an AI tile shows on the bar (build 240; Richard, 2026-12-25, on Weekly or Fable: « I should be able
// to choose »). Pure: the right-click menu offers the pairs, the tile reads the pick.

import type { UsageTier } from "../types/lucent";

/** The tile's limits, the picked ones first. No pick, or one that is gone from the plan: the list's own order fills in. */
export function barTiers<T extends Pick<UsageTier, "key">>(tiers: readonly T[], rows: readonly string[] | undefined): T[] {
  if (!rows?.length) return [...tiers];
  const picked = rows.flatMap((k) => tiers.find((t) => t.key === k) ?? []);
  return [...picked, ...tiers.filter((t) => !picked.includes(t))];
}

/** Every two limits to choose from, none when there is nothing to choose. */
export function rowPairs<T extends Pick<UsageTier, "key">>(tiers: readonly T[]): [T, T][] {
  const one = tiers.filter((t, i) => tiers.findIndex((o) => o.key === t.key) === i).slice(0, 4);
  return one.length < 3 ? [] : one.flatMap((a, i) => one.slice(i + 1).map((b): [T, T] => [a, b]));
}
