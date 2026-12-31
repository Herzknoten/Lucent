// Bar style « Islands » (build 243; Richard, 2026-12-25: « add it as a theme or style »): the full-width bar's zones as
// separate capsules packed around a centre pill. The idea of islands beside a pill comes from github.com/fursonek/smooth
// (see CREDITS.md); how it looks and all of this code is Herzbar's own. Pure sums here, scripts/check-isles.mjs runs them.

export type Box = { x: number; y: number; w: number; h: number };

/** The centre pill's id among the bar's tiles (never in the saved layout). */
export const PILL_ID = "centre-pill";

/** px the two sides must be more even by before a widget changes sides. */
const WORTH = 56;

/**
 * How many of the middle widgets stand before the pill, so both sides are about as long. `left` / `right`: px of what
 * always stands on that side. `prev`: the answer before; it stays unless another one is clearly better. `most`: px the
 * widgets before the pill may take, so that a bar too full for its screen still shows the whole pill.
 */
export function splitMiddle(left: number, right: number, middle: readonly number[], prev: number | null, most = Infinity): number {
  const total = middle.reduce((n, w) => n + w, 0);
  let before = 0;
  let best = 0;
  let bestOff = Infinity;
  let prevOff = Infinity;
  for (let k = 0; k <= middle.length; k++) {
    if (k > 0) before += middle[k - 1];
    if (k > 0 && before > most) break;
    const off = Math.abs(left + before - (right + total - before));
    if (off < bestOff) [best, bestOff] = [k, off];
    if (k === prev) prevOff = off;
  }
  return prev !== null && prevOff - bestOff < WORTH ? prev : best;
}

/** A CSS `path()` of rounded boxes, moved by `-dx`, `-dy`. */
export function isleClip(boxes: readonly Box[], radius: (b: Box) => number, dx: number, dy: number): string {
  const n = (v: number) => Number(v.toFixed(2));
  const one = (b: Box) => {
    const r = Math.max(0, Math.min(radius(b), b.w / 2, b.h / 2));
    const [l, t, w, h] = [n(b.x - dx), n(b.y - dy), n(b.w - 2 * r), n(b.h - 2 * r)];
    const arc = (x: number, y: number) => `a${n(r)} ${n(r)} 0 0 1 ${n(x)} ${n(y)}`;
    return `M${n(l + r)} ${t}h${w}${arc(r, r)}v${h}${arc(-r, r)}h${-w}${arc(-r, -r)}v${-h}${arc(r, -r)}z`;
  };
  return `path("${boxes.map(one).join("")}")`;
}

/** The islands as drawn now, page px, cut to the scrolling strip when the bar is too full. */
export function isleBoxes(pill: HTMLElement): Box[] {
  const strip = pill.querySelector<HTMLElement>(".lb-strip");
  const view = strip?.dataset.fade !== undefined ? strip.getBoundingClientRect() : null;
  return [...pill.querySelectorAll<HTMLElement>(".lb-isle-bg")].flatMap((el) => {
    const r = el.getBoundingClientRect();
    const inStrip = view !== null && strip!.contains(el);
    const left = inStrip ? Math.max(r.left, view.left) : r.left;
    const right = inStrip ? Math.min(r.right, view.right) : r.right;
    return right - left > 1 && r.height > 1 ? [{ x: left, y: r.top, w: right - left, h: r.height }] : [];
  });
}
