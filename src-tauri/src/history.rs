//! Long history for every curve (iStat Menus style ranges): each metric is kept at five ranges, each a ring of
//! averaged buckets sized so a graph gets 60 to 90 points whatever the range.
//!
//!   1 min:   1 s buckets   (60)   live only, not saved
//!   1 hour:  1 min buckets (60)
//!   1 day:   20 min        (72)
//!   1 week:  2 h           (84)
//!   1 month: 8 h           (90)
//!
//! The longer ranges are saved (`snapshot` / `restore`, JSON in the settings database) so they survive restarts.
//! Pure: no Windows and no I/O here, the callers feed samples and persist the snapshot.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Range {
    Minute,
    Hour,
    Day,
    Week,
    Month,
}

impl Range {
    pub const ALL: [Range; 5] = [Range::Minute, Range::Hour, Range::Day, Range::Week, Range::Month];

    /// (span, bucket), seconds.
    pub fn spec(self) -> (i64, i64) {
        match self {
            Range::Minute => (60, 1),
            Range::Hour => (3_600, 60),
            Range::Day => (86_400, 1_200),
            Range::Week => (604_800, 7_200),
            Range::Month => (2_592_000, 28_800),
        }
    }

    pub fn parse(s: &str) -> Option<Range> {
        Range::ALL.into_iter().find(|r| r.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Range::Minute => "minute",
            Range::Hour => "hour",
            Range::Day => "day",
            Range::Week => "week",
            Range::Month => "month",
        }
    }
}

/// One bucket: its start (unix s), the sum and count of the samples in it, and their maximum.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    pub start: i64,
    pub sum: f64,
    pub count: u32,
    pub max: f64,
}

impl Bucket {
    pub fn avg(&self) -> f64 {
        if self.count == 0 { 0.0 } else { self.sum / self.count as f64 }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Store {
    /// metric -> range -> buckets, oldest first.
    series: HashMap<String, HashMap<Range, VecDeque<Bucket>>>,
}

impl Store {
    /// Add one reading of `metric` taken at `ts` (unix seconds). Non-finite values are ignored.
    pub fn record(&mut self, metric: &str, ts: i64, value: f64) {
        if !value.is_finite() {
            return;
        }
        let ranges = self.series.entry(metric.to_string()).or_default();
        for range in Range::ALL {
            let (span, step) = range.spec();
            let start = ts - ts.rem_euclid(step);
            let ring = ranges.entry(range).or_default();
            match ring.back_mut() {
                Some(b) if b.start == start => {
                    b.sum += value;
                    b.count += 1;
                    b.max = b.max.max(value);
                }
                // A clock set back: drop the readings that now look newer than this one.
                Some(b) if b.start > start => {
                    while ring.back().is_some_and(|b| b.start > start) {
                        ring.pop_back();
                    }
                    ring.push_back(Bucket { start, sum: value, count: 1, max: value });
                }
                _ => ring.push_back(Bucket { start, sum: value, count: 1, max: value }),
            }
            while ring.front().is_some_and(|b| b.start <= ts - span) {
                ring.pop_front();
            }
        }
    }

    /// The `range` of `metric` as (bucket start in ms, average), oldest first, buckets older than the range left out.
    pub fn series(&self, metric: &str, range: Range, now: i64) -> Vec<(i64, f64)> {
        let (span, _) = range.spec();
        self.series
            .get(metric)
            .and_then(|r| r.get(&range))
            .map(|ring| ring.iter().filter(|b| b.start > now - span).map(|b| (b.start * 1000, b.avg())).collect())
            .unwrap_or_default()
    }

    /// What is worth saving: every range but the live minute.
    pub fn snapshot(&self) -> Store {
        let series = self
            .series
            .iter()
            .map(|(m, r)| (m.clone(), r.iter().filter(|(range, _)| **range != Range::Minute).map(|(k, v)| (*k, v.clone())).collect()))
            .collect();
        Store { series }
    }

    /// Bring saved ranges back (startup). Readings recorded since start win over saved buckets at the same time.
    pub fn restore(&mut self, saved: Store) {
        for (metric, ranges) in saved.series {
            let mine = self.series.entry(metric).or_default();
            for (range, ring) in ranges {
                if range == Range::Minute {
                    continue;
                }
                let live = mine.entry(range).or_default();
                let first_live = live.front().map(|b| b.start).unwrap_or(i64::MAX);
                let mut merged: VecDeque<Bucket> = ring.into_iter().filter(|b| b.start < first_live).collect();
                merged.extend(live.drain(..));
                *live = merged;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The app's store: fed by the telemetry thread and the usage pollers, saved in the settings database.
// ---------------------------------------------------------------------------------------------

static STORE: once_cell::sync::Lazy<parking_lot::Mutex<Store>> = once_cell::sync::Lazy::new(|| parking_lot::Mutex::new(Store::default()));
const SAVE_KEY: &str = "history.v1";

pub fn record(metric: &str, value: f64) {
    STORE.lock().record(metric, chrono::Utc::now().timestamp(), value);
}

pub fn query(metric: &str, range: Range) -> Vec<(i64, f64)> {
    STORE.lock().series(metric, range, chrono::Utc::now().timestamp())
}

/// Startup: bring back the saved ranges.
pub fn load(db: &crate::storage::db::Db) {
    if let Some(saved) = db.kv_get(SAVE_KEY).and_then(|s| serde_json::from_str::<Store>(&s).ok()) {
        STORE.lock().restore(saved);
    }
}

/// Every few minutes and at exit.
pub fn save(db: &crate::storage::db::Db) {
    let snapshot = STORE.lock().snapshot();
    if let Ok(json) = serde_json::to_string(&snapshot) {
        let _ = db.kv_set(SAVE_KEY, &json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_in_one_bucket_are_averaged() {
        let mut s = Store::default();
        let t = 1_700_000_040; // a minute boundary
        s.record("cpu", t, 10.0);
        s.record("cpu", t + 30, 30.0);
        s.record("cpu", t + 60, 50.0);
        assert_eq!(s.series("cpu", Range::Hour, t + 60), vec![(t * 1000, 20.0), ((t + 60) * 1000, 50.0)]);
        // The minute range keeps each second.
        // The minute range: the last 60 s, so at t+60 the reading at t has left and t+30, t+60 remain.
        assert_eq!(s.series("cpu", Range::Minute, t + 60), vec![((t + 30) * 1000, 30.0), ((t + 60) * 1000, 50.0)]);
    }

    #[test]
    fn each_range_keeps_only_its_span() {
        let mut s = Store::default();
        let t0 = 1_700_000_000;
        for i in 0..(3 * 3600) {
            s.record("cpu", t0 + i, (i % 100) as f64);
        }
        let now = t0 + 3 * 3600 - 1;
        let hour = s.series("cpu", Range::Hour, now);
        assert!((59..=61).contains(&hour.len()), "{}", hour.len());
        assert_eq!(s.series("cpu", Range::Minute, now).len(), 60);
        let day = s.series("cpu", Range::Day, now);
        assert_eq!(day.len(), 10, "3 h in 20 min buckets (the first one partial)");
    }

    #[test]
    fn saved_ranges_survive_a_restart_but_the_minute_does_not() {
        let mut before = Store::default();
        let t = 1_700_000_000;
        for i in 0..600 {
            before.record("battery", t + i, 80.0);
        }
        let json = serde_json::to_string(&before.snapshot()).unwrap();
        let mut after = Store::default();
        after.record("battery", t + 900, 70.0);
        after.restore(serde_json::from_str(&json).unwrap());
        let hour = after.series("battery", Range::Hour, t + 900);
        assert_eq!(hour.first().map(|p| p.1), Some(80.0));
        assert_eq!(hour.last().map(|p| p.1), Some(70.0));
        assert_eq!(after.series("battery", Range::Minute, t + 900).len(), 1, "only the reading since restart");
    }

    #[test]
    fn a_clock_set_back_does_not_leave_future_points() {
        let mut s = Store::default();
        s.record("cpu", 1_700_003_600, 50.0);
        s.record("cpu", 1_700_000_000, 10.0);
        assert!(s.series("cpu", Range::Hour, 1_700_000_000).iter().all(|p| p.0 <= 1_700_000_000 * 1000));
        s.record("cpu", 1_700_000_000, f64::NAN);
        assert_eq!(s.series("cpu", Range::Hour, 1_700_000_000), vec![(1_699_999_980 * 1000, 10.0)]);
    }
}
