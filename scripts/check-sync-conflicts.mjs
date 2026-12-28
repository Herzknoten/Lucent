// Self-check for src/lib/syncConflicts.ts: node scripts/check-sync-conflicts.mjs
import assert from "node:assert/strict";
import { conflictTime, newConflicts } from "../src/lib/syncConflicts.ts";

const now = new Date(2026, 11, 28, 16, 0).getTime();
const at = (stamp, folder = "Docs") => ({ folder, path: `a/deck.sync-conflict-${stamp}-ABCDEFG.pptx` });
assert.equal(conflictTime(at("20261212-101500").path), new Date(2026, 11, 12, 10, 15).getTime());
const old = at("20261212-101500");
const fresh = at("20261227-090000");
const undated = { folder: "Docs", path: "odd name.pptx" };
assert.deepEqual(newConflicts([old, fresh, undated], [], now), [fresh, undated]);
assert.deepEqual(newConflicts([old, fresh, undated], [`Docs|${fresh.path}`], now), [undated]);
// The same file name in another folder is another conflict.
assert.deepEqual(newConflicts([fresh], [`Other|${fresh.path}`], now), [fresh]);
console.log("sync conflicts: ok");
