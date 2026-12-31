// Self-check for src/lib/usageRows.ts: node scripts/check-usage-rows.mjs
import assert from "node:assert/strict";
import { barTiers, rowPairs, smallTier } from "../src/lib/usageRows.ts";

const tiers = ["five_hour", "fable", "seven_day"].map((key) => ({ key }));
const keys = (l) => l.map((t) => t.key).join(" ");
assert.equal(keys(barTiers(tiers, undefined)), "five_hour fable seven_day");
assert.equal(keys(barTiers(tiers, ["five_hour", "seven_day"])), "five_hour seven_day fable");
// A limit the plan no longer has: the next one in the list takes its row.
assert.equal(keys(barTiers(tiers, ["seven_day", "gone"])), "seven_day five_hour fable");
assert.deepEqual(rowPairs(tiers).map(keys), ["five_hour fable", "five_hour seven_day", "fable seven_day"]);
assert.deepEqual(rowPairs(tiers.slice(0, 2)), []);
// The smallest size: the pick; without one (or gone from the plan) the fullest of the two rows, or of all.
const full = [["five_hour", 20], ["fable", 90], ["seven_day", 40]].map(([key, percent]) => ({ key, percent }));
const codex = { key: "codex", percent: 99 };
assert.equal(smallTier(full, undefined, undefined, codex).key, "fable");
assert.equal(smallTier(full, undefined, "seven_day", codex).key, "seven_day");
assert.equal(smallTier(full, ["five_hour", "fable"], "seven_day").key, "seven_day");
assert.equal(smallTier(full, undefined, "codex", codex).key, "codex");
assert.equal(smallTier(full, undefined, "codex").key, "fable");
assert.equal(smallTier(full, ["five_hour", "seven_day"], "gone").key, "seven_day");
assert.equal(smallTier([], undefined, "seven_day"), undefined);
console.log("usage rows: ok");
