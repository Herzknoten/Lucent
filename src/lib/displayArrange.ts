/**
 * « Arrange displays » (build 213): where a display dragged in the diagram comes to rest. Windows wants every display
 * to share an edge with another and none to overlap, so a dragged display always ends flush against a neighbour;
 * along that edge it snaps into line (tops, bottoms, middles; or lefts, rights, middles) when it comes close.
 * All numbers are display pixels.
 */
export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

const overlap = (a0: number, a1: number, b0: number, b1: number) => Math.min(a1, b1) - Math.max(a0, b0);
const overlaps = (a: Box, b: Box) => overlap(a.x, a.x + a.w, b.x, b.x + b.w) > 0 && overlap(a.y, a.y + a.h, b.y, b.y + b.h) > 0;

/** At least this much of the two edges must face each other, or Windows treats the pair as apart. */
export const MIN_SHARED = 80;

/** The value in `to` nearest to `v` when within `near`, else `v`. */
function pull(v: number, to: number[], near: number): number {
  let best = v;
  let gap = near + 1;
  for (const t of to) {
    if (Math.abs(t - v) < gap) [best, gap] = [t, Math.abs(t - v)];
  }
  return gap <= near ? best : v;
}

/**
 * `moving` dropped at its free position: flush against the nearest side of one of `others`, in line with it when
 * within `near` px, never on top of another display. Returns `moving` unchanged when there is nowhere to go.
 */
export function settle(dropped: Box, others: Box[], near: number): Box {
  // Whole pixels: the diagram hands over fractions.
  const moving = { ...dropped, x: Math.round(dropped.x), y: Math.round(dropped.y) };
  let best: Box | null = null;
  let cost = Infinity;
  const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
  for (const o of others) {
    // Along a left or right side the display slides up and down; along the top or bottom, left and right.
    const ys = [o.y, o.y + o.h - moving.h, o.y + (o.h - moving.h) / 2].map(Math.round);
    const xs = [o.x, o.x + o.w - moving.w, o.x + (o.w - moving.w) / 2].map(Math.round);
    const y = clamp(pull(moving.y, ys, near), o.y - moving.h + MIN_SHARED, o.y + o.h - MIN_SHARED);
    const x = clamp(pull(moving.x, xs, near), o.x - moving.w + MIN_SHARED, o.x + o.w - MIN_SHARED);
    const spots: Box[] = [
      { ...moving, x: o.x + o.w, y },
      { ...moving, x: o.x - moving.w, y },
      { ...moving, x, y: o.y + o.h },
      { ...moving, x, y: o.y - moving.h },
    ];
    for (const s of spots) {
      if (others.some((b) => overlaps(s, b))) continue;
      const d = Math.hypot(s.x - moving.x, s.y - moving.y);
      if (d < cost) [best, cost] = [s, d];
    }
  }
  return best ?? moving;
}

/** How the settled display sits against the neighbour it touches, for the caption: « tops level », « 884 px higher ». */
export function relation(a: Box, others: Box[]): string {
  for (const o of others) {
    const side = a.x === o.x + o.w || a.x + a.w === o.x;
    const stacked = a.y === o.y + o.h || a.y + a.h === o.y;
    if (side && overlap(a.y, a.y + a.h, o.y, o.y + o.h) > 0) {
      if (a.y === o.y) return "tops level";
      if (a.y + a.h === o.y + o.h) return "bottoms level";
      if (Math.abs(a.y + a.h / 2 - (o.y + o.h / 2)) < 1) return "middles level";
      return `top ${Math.abs(a.y - o.y)} px ${a.y < o.y ? "higher" : "lower"}`;
    }
    if (stacked && overlap(a.x, a.x + a.w, o.x, o.x + o.w) > 0) {
      if (a.x === o.x) return "left edges level";
      if (a.x + a.w === o.x + o.w) return "right edges level";
      if (Math.abs(a.x + a.w / 2 - (o.x + o.w / 2)) < 1) return "centred";
      return `left edge ${Math.abs(a.x - o.x)} px to the ${a.x < o.x ? "left" : "right"}`;
    }
  }
  return "apart";
}
