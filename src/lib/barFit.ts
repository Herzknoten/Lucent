// Which size each tile of the full-width bar gets on this screen (build 238; Richard, 2026-12-25: « widgets that I want
// to always be in 2x1 or 3x1 … the other ones can be minimized », and on an ultrawide « expand to show as much
// information down there as possible, without crowding out other stuff in the taskbar »).
//
// A tile marked « always this size » (`fixed`) never changes. The others have the chosen size as their aim: with room to
// spare they grow, and a crowded bar gives that back first, then goes below the chosen size. Every screen's bar decides
// for itself. Pure: DockContainer measures, this only does the sums.

import type { Span } from "../types/lucent";

export type Size = Exclude<Span, "auto">;
const ORDER: Size[] = ["1x1", "2x1", "3x1"];

export interface FitTile {
  id: string;
  /** 2: the centred middle; 4: the tray side, which never goes below its chosen size. */
  zone: number;
  /** The chosen size. */
  want: Size;
  fixed: boolean;
  /** Sizes it may take by itself, `want` included. */
  sizes: readonly Span[];
  /** Largest size it may grow to by itself (absent: no growing, a larger tile would show nothing more). */
  growTo?: Size;
}

/** px a tile takes at a size: measured when it was last shown so, an estimate before that. */
export type WidthOf = (id: string, size: Size) => number;

export interface FitRoom {
  /** Unused px on the bar as it stands now; negative: that much does not fit. */
  free: number;
  /** Sizes on screen while `free` was measured. */
  now: ReadonlyMap<string, Size>;
}

/** Empty px on the whole bar: a new growth must leave this (a few more app icons), one already there keeps its room down
 *  to `KEEP`. The distance between the two is what stops a tile flipping back and forth. The whole bar and not the gap
 *  beside the centred middle: with many apps open the middle rests against them, and nothing grew next to 1000 empty px. */
export const LEAVE = 320;
export const KEEP = 64;
/** A tile that went below its chosen size comes back only with this much to spare. */
export const BACK = 24;

const rank = (s: Size) => ORDER.indexOf(s);

/** Sizes for every tile; `prev` is the answer before (empty: none yet). */
export function fitBar(tiles: readonly FitTile[], room: FitRoom, widthOf: WidthOf, prev: ReadonlyMap<string, Size>, grow: boolean): Map<string, Size> {
  const plan = new Map<string, Size>();
  let free = room.free;
  const step = (t: FitTile, from: Size, to: Size) => free - widthOf(t.id, to) + widthOf(t.id, from);
  // The bar with every tile at its chosen size.
  for (const t of tiles) {
    plan.set(t.id, t.want);
    const now = room.now.get(t.id);
    if (now && now !== t.want) free = step(t, now, t.want);
  }

  if (free < 0 || tiles.some((t) => below(prev.get(t.id), t))) {
    // Crowded: the middle's flexible tiles from the right, all one step first, then the next.
    const flexible = tiles.filter((t) => t.zone === 2 && !t.fixed).reverse();
    const target = (t: FitTile, to: Size) => t.sizes.includes(to) && rank(to) < rank(plan.get(t.id)!);
    const missing = () => {
      // Already down there: it stays down until there is room to spare, so the next px does not flip it.
      const held = flexible.some((t) => below(prev.get(t.id), t) && rank(prev.get(t.id)!) < rank(plan.get(t.id)!));
      return free < (held ? BACK : 0);
    };
    for (const to of ["2x1", "1x1"] as const) {
      for (const t of flexible) {
        if (!missing()) return plan;
        if (!target(t, to)) continue;
        free = step(t, plan.get(t.id)!, to);
        plan.set(t.id, to);
      }
    }
    // A tile below its chosen size comes before any other growing past its own.
    if (tiles.some((t) => below(plan.get(t.id), t))) return plan;
  }

  if (!grow) return plan;
  // Room to spare: every tile one step up before any goes to the largest, the middle before the tray side.
  const growing = tiles.filter((t) => !t.fixed && t.growTo).sort((a, b) => a.zone - b.zone);
  for (const to of ["2x1", "3x1"] as const) {
    for (const t of growing) {
      const at = plan.get(t.id)!;
      if (rank(to) <= rank(at) || rank(to) > rank(t.growTo!) || !t.sizes.includes(to)) continue;
      const after = step(t, at, to);
      const had = prev.get(t.id);
      if (after < (had && rank(had) >= rank(to) ? KEEP : LEAVE)) continue;
      free = after;
      plan.set(t.id, to);
    }
  }
  return plan;
}

function below(size: Size | undefined, t: FitTile): boolean {
  return !!size && rank(size) < rank(t.want);
}

export function sameFit(a: ReadonlyMap<string, Size>, b: ReadonlyMap<string, Size>): boolean {
  return a.size === b.size && [...a].every(([id, s]) => b.get(id) === s);
}
