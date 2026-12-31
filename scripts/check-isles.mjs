// Self-check for the « Islands » bar style's sums (Node >= 23 strips the TypeScript types): node scripts/check-isles.mjs
import assert from "node:assert/strict";
import { isleClip, splitMiddle } from "../src/lib/isles.ts";

// Even sides: four equal widgets between equal ends stand two and two.
assert.equal(splitMiddle(200, 200, [100, 100, 100, 100], null), 2);
// A long left end pushes the widgets to the right of the pill, and the other way round.
assert.equal(splitMiddle(900, 100, [100, 100, 100], null), 0);
assert.equal(splitMiddle(100, 900, [100, 100, 100], null), 3);
assert.equal(splitMiddle(100, 100, [], null), 0);

// A small change of width never moves a widget across the pill; a clear one does.
assert.equal(splitMiddle(200, 200, [100, 100, 100], 1), 1);
assert.equal(splitMiddle(210, 190, [100, 100, 100], 2), 2);
assert.equal(splitMiddle(500, 200, [100, 100, 100], 3), 0);
// The answer before may name more widgets than there are now (one was removed).
assert.equal(splitMiddle(100, 900, [100], 4), 1);

// Too full for the screen: no more before the pill than fit there, whatever stood there before.
assert.equal(splitMiddle(100, 900, [100, 100, 100], null, 210), 2);
assert.equal(splitMiddle(100, 900, [100, 100, 100], 3, 210), 2);
assert.equal(splitMiddle(100, 900, [100, 100, 100], null, -50), 0);

// The clip: one closed shape per island, inside its box, and no corner rounder than the box allows.
const clip = isleClip([{ x: 10, y: 5, w: 100, h: 40 }, { x: 130, y: 5, w: 30, h: 40 }], () => 99, 10, 5);
assert.equal(clip, 'path("M20 0h60a20 20 0 0 1 20 20v0a20 20 0 0 1 -20 20h-60a20 20 0 0 1 -20 -20v0a20 20 0 0 1 20 -20z' + 'M135 0h0a15 15 0 0 1 15 15v10a15 15 0 0 1 -15 15h0a15 15 0 0 1 -15 -15v-10a15 15 0 0 1 15 -15z")');
assert.equal(isleClip([], () => 9, 0, 0), 'path("")');

console.log("isles: ok");
