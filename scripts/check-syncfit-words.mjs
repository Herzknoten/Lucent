// Self-check for src/lib/syncfitWords.ts: node scripts/check-syncfit-words.mjs
import assert from "node:assert/strict";
import { plainError, plainReason, sendNotes, upper } from "../src/lib/syncfitWords.ts";

const excel = "it is open in Excel; save and close it, then send it again";
const inside = "model.xls is open in another program; save and close it, then send it again";
for (const t of [excel, inside]) {
  assert.equal(plainReason(t), t);
  assert.equal(plainError(`syncfit: Q3 plan.xlsx: ${t}`), t);
  assert.equal(plainError(`syncfit: ${t}`), t);
}
assert.equal(plainReason("source-open"), "it is open in another program; save and close it, then send it again");
// The table and the fallback stay as they were.
assert.equal(plainReason("insufficient-space"), "there is not enough free disk space");
assert.equal(plainReason("something-new"), "it could not be sent");
assert.equal(plainReason(null), "it could not be sent");
assert.equal(plainError("syncfit: big.iso: content-byte-limit"), "it is too large");
assert.equal(plainError("syncfit: big.iso: something-new"), "it could not be sent");
assert.equal(plainError("No copied files"), "no files are copied; copy them in Explorer first");

const plain = "sent as last saved at 14:02; it is open in Excel";
const folder = "model.xlsx was sent as last saved at 14:02; it is open in Excel. 1 more open file in it was also sent as last saved";
assert.equal(upper(excel), `I${excel.slice(1)}`);
assert.equal(upper(plain), `S${plain.slice(1)}`);
assert.equal(upper("it is too large"), "It is too large");
// A file's name keeps its own letters.
assert.equal(upper(inside), inside);
assert.equal(upper(folder), folder);

const now = Date.parse("2026-12-31T15:00:00Z");
const send = {
  exit: 0, at: "2026-12-31T14:59:00Z", finishedAt: "2026-12-31T14:59:30Z",
  items: [{ path: "C:\\a\\model.xlsx", state: "queued", reason: null, note: plain }, { path: "C:\\a\\b.txt", state: "queued", reason: null }, { path: "C:\\a\\Deal\\", state: "queued", reason: null, note: folder }, { path: "C:\\a\\c.xls", state: "refused", reason: excel }],
};
assert.deepEqual(sendNotes(send, now).map((n) => [n.name, n.note]), [["model.xlsx", plain], ["Deal", folder]]);
assert.deepEqual(sendNotes({ ...send, exit: null }, now), []);
assert.deepEqual(sendNotes(send, now + 25 * 3_600_000), []);
assert.equal(sendNotes({ ...send, at: null, finishedAt: null }, now).length, 2);
assert.deepEqual(sendNotes(null, now), []);
console.log("syncfit words: ok");
