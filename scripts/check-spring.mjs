// The bar's springs (src/lib/spring.ts): `node scripts/check-spring.mjs`
import assert from "node:assert/strict";
import { makeMotion, springEasing } from "../src/lib/spring.ts";

const points = (e) => e.easing.slice(7, -1).split(",").map(Number);
const peak = (e) => Math.max(...points(e));

for (const zeta of [0.45, 0.62, 0.8, 1]) {
  const p = points(springEasing(18, zeta));
  assert.ok(p.every(Number.isFinite) && p[0] === 0 && p.at(-1) === 1, `zeta ${zeta} runs from 0 to 1`);
  assert.ok(Math.abs(p.at(-2) - 1) < 0.004, `zeta ${zeta} has settled before it ends`);
  // Overshoot of a damped spring: exp(-zeta * pi / sqrt(1 - zeta^2)).
  const want = zeta < 1 ? Math.exp((-zeta * Math.PI) / Math.sqrt(1 - zeta * zeta)) : 0;
  assert.ok(Math.abs(Math.max(...p) - 1 - want) < 0.02, `zeta ${zeta} swings ${want.toFixed(3)} past`);
}
const springy = makeMotion("springy", "normal");
const calm = makeMotion("calm", "normal");
assert.ok(peak(springy.bounce) > 1.1 && peak(springy.follow) <= 1);
for (const e of [calm.panel, calm.follow, calm.bounce, calm.emerge(1)]) assert.ok(peak(e) <= 1, "calm never swings past");
assert.equal(calm.hopMs, 0);
assert.ok(makeMotion("springy", "snappy").panel.ms < springy.panel.ms && springy.panel.ms < makeMotion("springy", "relaxed").panel.ms);
assert.ok(springy.wave(0) === 0 && springy.wave(100) < springy.wave(300) && springy.wave(1e6) === 120);
assert.ok(peak(springy.emerge(1)) > peak(springy.emerge(0)), "what is near the pointer swings more");
console.log("springs ok");
