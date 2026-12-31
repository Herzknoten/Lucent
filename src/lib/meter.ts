/**
 * Level meter processing (Richard, 2026-12-13: « the microphone curve keeps bouncing when there's no sound around
 * me »). The raw peak follows room noise, which the laptop's mic gain lifts. Here:
 * - levels are dBFS, -60..0 mapped onto the bar;
 * - an adaptive noise gate: the room's noise ceiling (90th percentile of the last ~3 s heard while the gate was
 *   closed) is learned continuously; the meter opens 6 dB above it and closes under ceiling + 3 dB (hysteresis, no
 *   chatter). Open for 8 s without a pause (the room got louder: a fan, an air conditioner) it learns again;
 * - ballistics: instant attack, ~300 ms release, and a peak-hold tick that stays ~1 s and then falls.
 */

export const FLOOR_DB = -60;
const WINDOW_MS = 3000;
const OPEN_DB = 6;
const CLOSE_DB = 3;
const RELEASE_MS = 300;
const HOLD_MS = 1000;
/** Peak-hold tick fall speed once the hold ends, in dB per second. */
const FALL_DB_S = 30;

export function toDb(peak: number): number {
  return peak > 0 ? Math.max(FLOOR_DB, 20 * Math.log10(peak)) : FLOOR_DB;
}

/** dBFS -> bar fill 0..1. */
export function dbToFill(db: number): number {
  return Math.min(1, Math.max(0, (db - FLOOR_DB) / -FLOOR_DB));
}

export interface MeterReading {
  /** Bar fill 0..1 after the gate and the release. */
  fill: number;
  /** Peak-hold tick position 0..1 (0 = hidden). */
  hold: number;
  /** Current level in dBFS (ungated), for a tooltip. */
  db: number;
  /** The noise floor in dBFS. */
  floor: number;
  open: boolean;
}

const RELEARN_MS = 8000;
const MIN_NOISE_SAMPLES = 8;

export class MeterProcessor {
  /** Recent levels heard while the gate was closed (the room's noise). */
  private noise: { t: number; db: number }[] = [];
  /** Every recent level (for relearning). */
  private recent: { t: number; db: number }[] = [];
  private open = false;
  private openedAt = 0;
  private shown = FLOOR_DB;
  private holdDb = FLOOR_DB;
  private holdAt = 0;
  private last = 0;
  /** `gate`: false shows the raw level (an output meter has no room noise to hide). */
  constructor(private gate = true) {}

  private ceiling(): number {
    const sorted = this.noise.map((s) => s.db).sort((a, b) => a - b);
    return sorted[Math.floor((sorted.length - 1) * 0.9)] ?? FLOOR_DB;
  }

  push(peak: number, now: number): MeterReading {
    const db = toDb(peak);
    const dt = this.last ? Math.min(500, now - this.last) : 0;
    this.last = now;
    this.recent.push({ t: now, db });
    while (this.recent.length && this.recent[0].t < now - WINDOW_MS) this.recent.shift();
    let floor = this.ceiling();
    if (this.gate) {
      if (!this.open) {
        const learned = this.noise.length >= MIN_NOISE_SAMPLES;
        if (learned && db > floor + OPEN_DB) {
          this.open = true;
          this.openedAt = now;
        } else {
          this.noise.push({ t: now, db });
          while (this.noise.length > MIN_NOISE_SAMPLES && this.noise[0].t < now - WINDOW_MS) this.noise.shift();
        }
      } else if (db < floor + CLOSE_DB) {
        this.open = false;
      } else if (now - this.openedAt > RELEARN_MS) {
        // Never a pause for 8 s: the room itself got louder. Learn it again from the last 3 s.
        this.noise = [...this.recent];
        this.open = false;
      }
      floor = this.ceiling();
    } else {
      this.open = true;
    }
    const target = this.open ? db : FLOOR_DB;
    if (target >= this.shown) this.shown = target;
    else this.shown = target + (this.shown - target) * Math.exp(-dt / RELEASE_MS);
    if (this.shown >= this.holdDb) {
      this.holdDb = this.shown;
      this.holdAt = now;
    } else if (now - this.holdAt > HOLD_MS) {
      this.holdDb = Math.max(this.shown, this.holdDb - (FALL_DB_S * dt) / 1000);
    }
    const fill = dbToFill(this.shown);
    const hold = dbToFill(this.holdDb);
    return { fill: fill < 0.01 ? 0 : fill, hold: hold < 0.01 ? 0 : hold, db, floor, open: this.open };
  }
}
