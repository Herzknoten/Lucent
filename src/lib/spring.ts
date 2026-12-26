// The springs everything on the bar moves on (build 242). One table, so a press, an icon making room and a panel opening
// feel like the same material. How the table is organised (springs named after what they are for, a calm style without
// overshoot, three speeds, a wave from the pointer) follows the ideas of github.com/fursonek/smooth, whose `motion`
// crate is MIT or Apache-2.0; see CREDITS.md. No DOM in here: scripts/check-spring.mjs runs it.

export type MotionStyle = "springy" | "calm";
export type MotionSpeed = "relaxed" | "normal" | "snappy";

export interface Easing {
  /** A CSS easing, usable in stylesheets and in the Web Animations API. */
  easing: string;
  ms: number;
}

/**
 * Step response of a spring as a CSS `linear()` easing. `omega`: angular frequency (rad/s), `zeta`: damping ratio
 * (below 1 it swings past, 1 and above it does not).
 */
export function springEasing(omega = 18, zeta = 0.62, samples = 36): Easing {
  const z = Math.min(1, zeta);
  const settle = z < 1 ? 4.6 / (z * omega) : 7.5 / omega;
  const wd = omega * Math.sqrt(1 - z * z);
  const at = (t: number) => 1 - (z < 1 ? Math.exp(-z * omega * t) * (Math.cos(wd * t) + ((z * omega) / wd) * Math.sin(wd * t)) : Math.exp(-omega * t) * (1 + omega * t));
  // A spring never quite arrives: stretched by the last percent, so it does not snap at the end.
  const last = at(settle);
  const points = Array.from({ length: samples + 1 }, (_, i) => Number((at((settle * i) / samples) / last).toFixed(4)));
  return { easing: `linear(${points.join(", ")})`, ms: Math.round(settle * 1000) };
}

const PACE: Record<MotionSpeed, number> = { relaxed: 0.72, normal: 1, snappy: 1.4 };

export interface Motion {
  /** A card growing out of its tile. */
  panel: Easing;
  /** Something finding its new place: never past it. */
  follow: Easing;
  /** Something small that was let go, or has just appeared. */
  bounce: Easing;
  /** One hop of an app icon, ground to ground (0: no hopping). */
  hopMs: number;
  /** Light spreading from a click. */
  bloomMs: number;
  /** Coming back over the screen edge; `near` is 1 at the pointer and 0 far from it. */
  emerge(near: number): Easing;
  /** When the wave that starts at the pointer has come `px` far. */
  wave(px: number): number;
}

export function makeMotion(style: MotionStyle, speed: MotionSpeed): Motion {
  const k = PACE[speed] ?? 1;
  const spring = (omega: number, zeta: number) => springEasing(omega * k, style === "calm" ? 1 : zeta);
  return {
    panel: spring(17, 0.8),
    follow: spring(24, 1),
    bounce: spring(25, 0.45),
    hopMs: style === "calm" ? 0 : Math.round(620 / k),
    bloomMs: Math.round(420 / k),
    emerge: (near) => spring(22 + 4 * near, 0.8 - 0.22 * near),
    wave: (px) => Math.min(120, Math.max(0, px) / 8) / k,
  };
}
