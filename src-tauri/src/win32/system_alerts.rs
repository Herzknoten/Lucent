//! Alerts for problems that last (build 217): a hot processor, memory almost full, a drive almost full. The telemetry
//! thread steps them; the bar shows one toast per episode (`AutomationEngine.onSystemAlert`), so an episode that is
//! still going is sent again every minute and one held back by a meeting is shown after it.

/// One problem over time: it starts once the value has stayed high for the hold, and ends once it has stayed low for
/// as long. Between the two thresholds nothing changes, so a value hovering at the limit is one episode, not many.
#[derive(Debug, Default)]
pub struct Episode {
    since: Option<i64>,
    calm: Option<i64>,
    last: i64,
    on: bool,
}

/// A longer gap between two samples is sleep: what came before it says nothing about « for 2 minutes ».
const GAP_MS: i64 = 60_000;

impl Episode {
    /// The time (ms) the running episode began, or None when there is no episode.
    pub fn step(&mut self, now: i64, high: bool, low: bool, hold_ms: i64) -> Option<i64> {
        if hold_ms > 0 && self.last > 0 && now - self.last > GAP_MS {
            *self = Self::default();
        }
        self.last = now;
        if self.on {
            if !low {
                self.calm = None;
            } else if now - *self.calm.get_or_insert(now) >= hold_ms {
                (self.on, self.since, self.calm) = (false, None, None);
            }
        } else {
            if high {
                self.since.get_or_insert(now);
            } else if low {
                self.since = None;
            }
            self.on = self.since.is_some_and(|s| now - s >= hold_ms);
        }
        self.since.filter(|_| self.on)
    }
}

/// Small partitions (recovery, a vendor's tools) are always nearly full.
const SMALL_DRIVE_GB: f64 = 64.0;

/// Pure. (almost full, has room again) for a drive.
pub fn drive_state(free_gb: f64, total_gb: f64, limit_gb: f64) -> (bool, bool) {
    if total_gb < SMALL_DRIVE_GB { (false, true) } else { (free_gb < limit_gb, free_gb >= limit_gb + 5.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: i64 = 120_000;

    /// Steps an episode every 10 s with these temperatures against 90 / 85 °C; the times it was on.
    fn run(e: &mut Episode, from: i64, temps: &[f64]) -> Vec<bool> {
        temps.iter().enumerate().map(|(i, t)| e.step(from + i as i64 * 10_000, *t >= 90.0, *t < 85.0, HOLD).is_some()).collect()
    }

    #[test]
    fn heat_counts_after_two_minutes_and_a_short_peak_does_not() {
        let mut e = Episode::default();
        let on = run(&mut e, 1_000, &[95.0; 14]);
        assert_eq!(on.iter().position(|x| *x), Some(12), "on at the 120th second");
        // One minute of heat, then cool: nothing.
        let mut e = Episode::default();
        assert!(run(&mut e, 1_000, &[95.0, 95.0, 95.0, 95.0, 95.0, 95.0, 60.0, 60.0, 95.0, 95.0, 95.0, 95.0, 95.0, 95.0, 95.0]).iter().all(|x| !x));
    }

    #[test]
    fn hovering_at_the_limit_is_one_episode_until_it_has_cooled_for_as_long() {
        let mut e = Episode::default();
        let mut temps = vec![91.0, 88.0, 90.0, 87.0, 91.0, 88.0, 90.0, 87.0, 91.0, 88.0, 90.0, 87.0, 91.0];
        run(&mut e, 1_000, &temps);
        let begun = e.step(131_000, true, false, HOLD);
        assert_eq!(begun, Some(1_000));
        // A minute of cool in the middle does not end it: same start, so the bar shows no second toast.
        temps = vec![80.0; 6];
        assert!(run(&mut e, 141_000, &temps).iter().all(|x| *x));
        assert_eq!(e.step(201_000, true, false, HOLD), Some(1_000));
        // Two minutes of cool do.
        let on = run(&mut e, 211_000, &[80.0; 13]);
        assert!(on[11] && !on[12]);
    }

    #[test]
    fn sleep_does_not_count_as_two_minutes_of_heat() {
        let mut e = Episode::default();
        assert_eq!(e.step(1_000, true, false, HOLD), None);
        assert_eq!(e.step(1_000 + 3_600_000, true, false, HOLD), None);
    }

    #[test]
    fn a_drive_below_the_limit_counts_at_once_and_a_small_partition_never() {
        let mut e = Episode::default();
        let (high, low) = drive_state(9.0, 953.0, 15.0);
        assert_eq!(e.step(1_000, high, low, 0), Some(1_000));
        // Looked at every five minutes: still the same episode.
        assert_eq!(e.step(301_000, high, low, 0), Some(1_000));
        // 17 GB: neither almost full nor room again.
        assert_eq!(drive_state(17.0, 953.0, 15.0), (false, false));
        assert_eq!(drive_state(20.0, 953.0, 15.0), (false, true));
        assert_eq!(drive_state(0.1, 0.9, 15.0), (false, true));
    }
}
