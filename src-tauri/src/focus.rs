//! Focus score (build 150; Richard picked it on 2026-12-14 from the Rize-style proposals). Built on the screen-time
//! sampler: a « stay » is the time one app keeps the foreground. The score is the share of today's screen time spent
//! in stays of two minutes or more, so it is one number he can check against his own day. Also kept: how often he
//! changed app, the longest stay, and which apps he only glanced at (stays under 30 s), the usual interrupters.
//! Pure: the sampler feeds it once a second; nothing here reads the clock or the system.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const DEEP_S: i64 = 120;
pub const GLANCE_S: i64 = 30;
/// Under ten minutes of screen time a score says nothing.
pub const MIN_ACTIVE_S: i64 = 600;
pub const KEEP_DAYS: usize = 14;
pub const KV_KEY: &str = "focus_days";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FocusDay {
    pub active_s: i64,
    /// Seconds inside stays of `DEEP_S` or more.
    pub deep_s: i64,
    /// Changes from one app to another (coming back from a break is not one).
    pub switches: i64,
    pub longest_s: i64,
    /// App -> stays under `GLANCE_S`.
    pub glances: BTreeMap<String, i64>,
}

impl FocusDay {
    /// 0..100, or None before `MIN_ACTIVE_S` of screen time.
    pub fn score(&self) -> Option<u32> {
        (self.active_s >= MIN_ACTIVE_S).then(|| ((self.deep_s as f64 / self.active_s as f64) * 100.0).round().clamp(0.0, 100.0) as u32)
    }

    pub fn switches_per_hour(&self) -> Option<u32> {
        (self.active_s >= MIN_ACTIVE_S).then(|| (self.switches as f64 * 3600.0 / self.active_s as f64).round() as u32)
    }

    /// The app glanced at most, with its count; None under three glances.
    pub fn top_interrupter(&self) -> Option<(String, i64)> {
        self.glances.iter().max_by_key(|(_, n)| **n).filter(|(_, n)| **n >= 3).map(|(a, n)| (a.clone(), *n))
    }
}

#[derive(Debug, Default)]
pub struct Tracker {
    pub day: String,
    pub stats: FocusDay,
    /// The stay under way: app, seconds so far.
    stay: Option<(String, i64)>,
}

impl Tracker {
    pub fn resume(day: &str, stats: FocusDay) -> Self {
        Tracker { day: day.to_string(), stats, stay: None }
    }

    /// `secs` more of `app` in front on `day`; `None`: away or locked, which ends the stay without a switch.
    pub fn tick(&mut self, day: &str, app: Option<&str>, secs: i64) {
        if day != self.day {
            *self = Tracker::resume(day, FocusDay::default());
        }
        let Some(app) = app else {
            self.end_stay();
            return;
        };
        if self.stay.as_ref().is_some_and(|(a, _)| !a.eq_ignore_ascii_case(app)) {
            self.end_stay();
            self.stats.switches += 1;
        }
        let (_, so_far) = self.stay.get_or_insert_with(|| (app.to_string(), 0));
        let before = *so_far;
        *so_far += secs;
        self.stats.active_s += secs;
        // The whole stay counts as deep from the moment it reaches two minutes.
        if *so_far >= DEEP_S {
            self.stats.deep_s += if before >= DEEP_S { secs } else { *so_far };
        }
        self.stats.longest_s = self.stats.longest_s.max(*so_far);
    }

    fn end_stay(&mut self) {
        if let Some((app, secs)) = self.stay.take() {
            if secs < GLANCE_S {
                // One entry per app, whatever the case of its file name this time.
                let key = self.stats.glances.keys().find(|k| k.eq_ignore_ascii_case(&app)).cloned().unwrap_or(app);
                *self.stats.glances.entry(key).or_insert(0) += 1;
            }
        }
    }
}

/// The stored days with `day` set to `stats`, oldest dropped beyond `KEEP_DAYS`.
pub fn with_day(mut days: BTreeMap<String, FocusDay>, day: &str, stats: &FocusDay) -> BTreeMap<String, FocusDay> {
    days.insert(day.to_string(), stats.clone());
    while days.len() > KEEP_DAYS {
        let Some(oldest) = days.keys().next().cloned() else { break };
        days.remove(&oldest);
    }
    days
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &mut Tracker, app: Option<&str>, secs: i64) {
        for _ in 0..secs {
            t.tick("2026-12-14", app, 1);
        }
    }

    #[test]
    fn long_stays_are_deep_and_glances_name_the_interrupter() {
        let mut t = Tracker::default();
        run(&mut t, Some("Code"), 600); // 10 min: deep
        run(&mut t, Some("Slack"), 10); // glance
        run(&mut t, Some("Code"), 119); // just short of deep
        run(&mut t, Some("slack"), 5); // glance
        run(&mut t, Some("Code"), 200); // deep
        run(&mut t, Some("Slack"), 20); // glance (ended by the break)
        run(&mut t, None, 50);
        run(&mut t, Some("Code"), 66); // back from the break: not a switch
        let s = &t.stats;
        assert_eq!(s.active_s, 600 + 10 + 119 + 5 + 200 + 20 + 66);
        assert_eq!(s.deep_s, 800);
        assert_eq!(s.switches, 5);
        assert_eq!(s.longest_s, 600);
        assert_eq!(s.top_interrupter(), Some(("Slack".to_string(), 3)));
        assert_eq!(s.score(), Some(78)); // 800 / 1020
        assert_eq!(s.switches_per_hour(), Some(18)); // 5 * 3600 / 1020
    }

    #[test]
    fn a_short_day_has_no_score_and_a_new_day_starts_clean() {
        let mut t = Tracker::default();
        run(&mut t, Some("Code"), 300);
        assert_eq!(t.stats.score(), None);
        t.tick("2026-12-15", Some("Code"), 1);
        assert_eq!((t.day.as_str(), t.stats.active_s, t.stats.deep_s), ("2026-12-15", 1, 0));
    }

    #[test]
    fn a_restart_keeps_the_day_and_two_weeks_are_kept() {
        let mut t = Tracker::resume("2026-12-14", FocusDay { active_s: 1_000, deep_s: 500, ..Default::default() });
        run(&mut t, Some("Code"), 120);
        assert_eq!((t.stats.active_s, t.stats.deep_s), (1_120, 620));
        let mut days = BTreeMap::new();
        for d in 1..=20 {
            days = with_day(days, &format!("2026-11-{d:02}"), &FocusDay::default());
        }
        assert_eq!(days.len(), KEEP_DAYS);
        assert_eq!(days.keys().next().map(String::as_str), Some("2026-11-07"));
    }
}
