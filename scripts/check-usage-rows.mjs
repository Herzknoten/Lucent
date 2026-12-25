// Self-check for src/lib/usageRows.ts: node scripts/check-usage-rows.mjs
import assert from "node:assert/strict";
import { barTiers, rowPairs } from "../src/lib/usageRows.ts";

const tiers = ["five_hour", "fable", "seven_day"].map((key) => ({ key }));
const keys = (l) => l.map((t) => t.key).join(" ");
assert.equal(keys(barTiers(tiers, undefined)), "five_hour fable seven_day");
assert.equal(keys(barTiers(tiers, ["five_hour", "seven_day"])), "five_hour seven_day fable");
// A limit the plan no longer has: the next one in the list takes its row.
assert.equal(keys(barTiers(tiers, ["seven_day", "gone"])), "seven_day five_hour fable");
assert.deepEqual(rowPairs(tiers).map(keys), ["five_hour fable", "five_hour seven_day", "fable seven_day"]);
assert.deepEqual(rowPairs(tiers.slice(0, 2)), []);
console.log("usage rows: ok");
