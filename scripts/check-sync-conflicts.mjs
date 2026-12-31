// Self-check for src/lib/syncConflicts.ts: node scripts/check-sync-conflicts.mjs
import assert from "node:assert/strict";
import { conflictTime, newConflicts, seenAtFirst } from "../src/lib/syncConflicts.ts";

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
// OneDrive's copies of the first day are known; one that comes later is news.
const onedrive = { folder: "Docs", path: "a/plan-Richard-DELL.pdf" };
assert.deepEqual(newConflicts([onedrive, fresh], null, now), [fresh]);
const first = seenAtFirst([onedrive, fresh]);
assert.deepEqual(first, [`Docs|${onedrive.path}`]);
assert.deepEqual(newConflicts([onedrive, undated], first, now), [undated]);
assert.deepEqual(newConflicts([onedrive], [], now), [onedrive]);
console.log("sync conflicts: ok");
