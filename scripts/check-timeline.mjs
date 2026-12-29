// Self-check for src/lib/timeline.ts: node scripts/check-timeline.mjs
import assert from "node:assert/strict";
import { kindOf, timelineDay } from "../src/lib/timeline.ts";

const t = (day, h, m = 0) => new Date(2026, 11, day, h, m).getTime();
const ev = (uid, a, b, more = {}) => ({ uid, title: uid, start: new Date(a).toISOString(), end: new Date(b).toISOString(), allDay: false, location: null, url: null, calendar: null, ...more });
const ids = (d) => d.slots.map((x) => x.e.uid);

const call = ev("call", t(28, 19), t(28, 19, 30), { withOthers: true });
const pickup = ev("pickup", t(29, 15, 30), t(29, 16));
const holiday = ev("holiday", t(28, 0), t(29, 0), { allDay: true });
const all = [pickup, holiday, call];

assert.equal(kindOf(call), "meetings");
assert.equal(kindOf(pickup), "own");
assert.equal(kindOf({ ...pickup, join: "https://x" }), "meetings");
assert.equal(kindOf({ ...call, unanswered: true, free: true }), "invites");
assert.equal(kindOf({ ...pickup, free: true }), "free");
assert.equal(kindOf(holiday), "allDay");

// Midday: today only, from 7:00 to midnight, and an all-day event only when asked for.
let d = timelineDay(all, ["allDay"], true, t(28, 12));
assert.deepEqual([ids(d), d.from, d.to, d.midnight, d.allDay.length], [["call"], t(28, 7), t(29, 0), null, 0]);
assert.equal(timelineDay(all, [], true, t(28, 12)).allDay.length, 1);
// Something is still to come tonight: today stays.
assert.equal(timelineDay(all, ["allDay"], true, t(28, 18, 30)).midnight, null);
// 11:30 PM, nothing left: tomorrow's pickup shows, with midnight on the track.
d = timelineDay(all, ["allDay"], true, t(28, 23, 30));
assert.deepEqual([ids(d), d.from, d.to, d.midnight], [["pickup"], t(28, 22, 30), t(30, 0), t(29, 0)]);
// Switched off, or tomorrow empty: today.
assert.equal(timelineDay(all, ["allDay"], false, t(28, 23, 30)).to, t(29, 0));
assert.equal(timelineDay([call], ["allDay"], true, t(28, 23, 30)).to, t(29, 0));
// After midnight it is simply today's.
d = timelineDay(all, ["allDay"], true, t(29, 1));
assert.deepEqual([ids(d), d.from, d.midnight], [["pickup"], t(29, 0), null]);
// A hidden kind is gone and does not hold the evening back.
d = timelineDay([ev("late", t(28, 23), t(28, 23, 50), { free: true }), pickup], ["free"], true, t(28, 20));
assert.deepEqual(ids(d), ["pickup"]);
// An event of no length still shows.
assert.deepEqual(ids(timelineDay([ev("dot", t(28, 14), t(28, 14))], [], true, t(28, 12))), ["dot"]);
console.log("timeline: ok");
