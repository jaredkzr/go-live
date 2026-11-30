//! Chart windows and bucket sizes, as in Go Live's `TrendRange.kt` and
//! `Resampling.kt`; the sizes come from `shared/spec.json`.

use chrono::{Local, Offset, TimeZone};
use serde::Serialize;

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

use crate::spec;

/// The chart spans offered, as (key, label, span).
pub const RANGES: [(&str, &str, i64); 6] = spec::RANGES;

pub fn range_span(name: &str) -> Option<i64> {
    RANGES.iter().find(|(n, ..)| *n == name).map(|(.., s)| *s)
}

/// The smallest nice bucket giving at most 300 points over `span`; one day at most.
pub fn bucket_for(span: i64) -> i64 {
    spec::NICE_BUCKETS_MS.into_iter().find(|b| b * spec::TARGET_POINTS >= span).unwrap_or(DAY)
}

/// The nice bucket closest to `ms` from above, for a requested size.
pub fn nice_bucket(ms: i64) -> i64 {
    spec::NICE_BUCKETS_MS.into_iter().find(|b| *b >= ms).unwrap_or(DAY)
}

/// [from, to) in epoch ms, split into buckets of `bucket` shifted by `offset`
/// (the local UTC offset, so buckets start on local hours and midnight).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Window {
    pub from: i64,
    pub to: i64,
    pub bucket: i64,
    pub offset: i64,
}

/// Aggregates for one bucket.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bucket {
    pub start: i64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub count: i64,
    /// Readings from each receiver: (phone id, or None for the desktop; count).
    pub receivers: Vec<(Option<i64>, i64)>,
}

/// The start of the bucket holding `time`; matches the SQL in `Store::series`.
pub fn bucket_start(time: i64, bucket: i64, offset: i64) -> i64 {
    (time + offset).div_euclid(bucket) * bucket - offset
}

/// The longest step between bucket starts drawn as one line: a missed bucket
/// or two is not an outage, ten minutes without a reading is. The dashboard
/// draws (app.js, from /api/meta's `gap`); this is its rule, for the shared cases.
#[cfg(test)]
pub fn gap_ms(bucket: i64) -> i64 {
    (spec::GAP_BUCKETS * bucket).max(spec::GAP_MIN_MS)
}

/// The local UTC offset at `time`, in ms.
pub fn local_offset(time: i64) -> i64 {
    offset_in(&Local, time)
}

pub fn offset_in<Tz: TimeZone>(tz: &Tz, time: i64) -> i64 {
    tz.timestamp_millis_opt(time).single().map_or(0, |t| t.offset().fix().local_minus_utc() as i64 * 1000)
}

/// The window of `span` ending with the bucket that holds `now`.
pub fn window_ending(now: i64, span: i64, bucket: i64, offset: i64) -> Window {
    let to = bucket_start(now, bucket, offset) + bucket;
    Window { from: to - span, to, bucket, offset }
}

/// The window [from, to) in buckets of about (to - from) / 300.
pub fn window_between(from: i64, to: i64, bucket: Option<i64>, offset: i64) -> Window {
    let bucket = bucket.map(nice_bucket).unwrap_or_else(|| bucket_for(to - from));
    Window { from, to, bucket, offset }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_buckets_start_at_local_midnight() {
        let offset = -5 * HOUR; // UTC-5
        let now = 1_795_636_800_000 + 20 * HOUR + 17 * MINUTE;
        let w = window_ending(now, 7 * DAY, DAY, offset);
        assert_eq!((w.to + offset).rem_euclid(DAY), 0);
        assert_eq!(w.to - w.from, 7 * DAY);
        assert!(w.to > now && w.to - now <= DAY);
    }
}
