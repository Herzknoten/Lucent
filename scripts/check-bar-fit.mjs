// Self-check for the tile sizes on the full-width bar (src/lib/barFit.ts), no test runner:
//   node scripts/check-bar-fit.mjs
import assert from "node:assert/strict";
import { fitBar, KEEP, LEAVE, sameFit } from "../src/lib/barFit.ts";

const S123 = ["1x1", "2x1", "3x1"];
const UNITS = { "1x1": 100, "2x1": 206, "3x1": 312 };
const tile = (id, want, over = {}) => ({ id, zone: 2, want, fixed: false, sizes: S123, growTo: "3x1", ...over });

/** A bar `width` px wide with `left` px of apps: fits, shows the answer, fits again until it stands. */
function settle(tiles, width, left, prev = new Map(), grow = true, widths = () => UNITS) {
  const w = (id, s) => widths(id)[s];
  let now = prev.size ? prev : new Map(tiles.map((t) => [t.id, t.want]));
  for (let round = 0; round < 6; round++) {
    const sum = (zone) => tiles.filter((t) => t.zone === zone).reduce((n, t) => n + w(t.id, now.get(t.id)), 0);
    const right = 300 + sum(4);
    const next = fitBar(tiles, { free: width - left - sum(2) - right, now }, w, now, grow);
    if (sameFit(next, now)) return { sizes: now, rounds: round, free: width - left - sum(2) - right };
    now = next;
  }
  assert.fail("the sizes never settle");
}
const show = (r) => Object.fromEntries(r.sizes);

const bar = [tile("media", "2x1"), tile("claude", "2x1", { fixed: true }), tile("cpu", "1x1"), tile("weather", "1x1")];

// An ultrawide: everything flexible grows, the fixed one stays.
assert.deepEqual(show(settle(bar, 3440, 600)), { media: "3x1", claude: "2x1", cpu: "3x1", weather: "3x1" });
// Many apps open: the middle rests against them, and the empty side is still used.
assert.ok([...settle(bar, 3440, 1500).sizes].some(([id, s]) => s > bar.find((t) => t.id === id).want));
// Switched off, or nothing more to show: the chosen sizes.
assert.deepEqual(show(settle(bar, 3440, 600, new Map(), false)), { media: "2x1", claude: "2x1", cpu: "1x1", weather: "1x1" });
assert.equal(show(settle([tile("a", "1x1", { growTo: undefined })], 3440, 600)).a, "1x1");
assert.equal(show(settle([tile("a", "1x1", { growTo: "2x1" })], 3440, 600)).a, "2x1");
// Everybody gets the middle size before anybody the largest.
const some = show(settle(bar, 2100, 600));
assert.ok(some.cpu !== "1x1" && some.weather !== "1x1" && some.media === "2x1", JSON.stringify(some));
// A small laptop: the flexible ones shrink from the right, the fixed one never.
const small = [tile("media", "2x1"), tile("claude", "3x1", { fixed: true }), tile("weather", "2x1")];
assert.deepEqual(show(settle(small, 1330, 400)), { media: "2x1", claude: "3x1", weather: "1x1" });
assert.deepEqual(show(settle(small, 1000, 400)), { media: "1x1", claude: "3x1", weather: "1x1" });
// A step at a time: 3x1 goes to 2x1 before anything goes to 1x1.
assert.deepEqual(show(settle([tile("a", "3x1"), tile("b", "3x1")], 1120, 400)), { a: "2x1", b: "2x1" });
// The tray side may grow, never goes below its chosen size.
assert.equal(show(settle([tile("clock", "2x1", { zone: 4 })], 700, 400)).clock, "2x1");
assert.equal(show(settle([tile("clock", "1x1", { zone: 4, growTo: "2x1" })], 3440, 600)).clock, "2x1");

// Apps open one after another: growth is given back before the middle is touched, and nothing flips.
let held = settle(bar, 2560, 500);
for (let left = 500; left < 1500; left += 7) {
  const next = settle(bar, 2560, left, held.sizes);
  const grown = [...next.sizes].some(([id, s]) => s > bar.find((t) => t.id === id).want);
  if (grown) assert.ok(next.free >= KEEP, `left ${left}: only ${next.free} px free`);
  const back = settle(bar, 2560, left - 7, next.sizes);
  for (const [id, s] of back.sizes) assert.ok(s <= held.sizes.get(id) , `left ${left}: ${id} flips`);
  held = next;
}
assert.ok(LEAVE > 2 * KEEP);

// Any bar, any order of sizes before it: it settles, stays settled, keeps the fixed ones and never overflows needlessly.
let seed = 7;
const rnd = (n) => (seed = (seed * 48271) % 2147483647) % n;
for (let run = 0; run < 20000; run++) {
  const tiles = Array.from({ length: 1 + rnd(9) }, (_, i) => tile(`t${i}`, S123[rnd(3)], { fixed: rnd(4) === 0, zone: rnd(4) === 0 ? 4 : 2, growTo: [undefined, "2x1", "3x1"][rnd(3)] }));
  const own = new Map(tiles.map((t) => [t.id, (() => { const a = 30 + rnd(90), b = a + rnd(140); return { "1x1": a, "2x1": b, "3x1": b + rnd(160) }; })()]));
  const prev = new Map(tiles.map((t) => [t.id, t.fixed ? t.want : S123[rnd(3)]]));
  const r = settle(tiles, 900 + rnd(3000), 100 + rnd(900), prev, rnd(5) > 0, (id) => own.get(id));
  for (const t of tiles) {
    const s = r.sizes.get(t.id);
    if (t.fixed) assert.equal(s, t.want);
    if (t.zone === 4) assert.ok(s >= t.want);
    if (s > t.want) assert.ok(t.growTo && s <= t.growTo);
  }
  const canShrink = tiles.some((t) => t.zone === 2 && !t.fixed && r.sizes.get(t.id) !== "1x1" && own.get(t.id)["1x1"] < own.get(t.id)[r.sizes.get(t.id)]);
  if (r.free < 0) assert.ok(!canShrink, "does not fit although a flexible tile could still shrink");
}
console.log("bar fit: ok");
