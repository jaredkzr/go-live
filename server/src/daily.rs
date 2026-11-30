//! Per-day statistics over local calendar days: average, range, and how long
//! the readings spent in each health band.

use chrono::{NaiveDate, TimeZone};
use serde::Serialize;

use crate::metric::Metric;
use crate::trend::MINUTE;

/// A reading stands for the time until the next one, up to this long; a longer
/// gap is the Go being out of range or off, not a measurement.
const MAX_WEIGHT: i64 = 10 * MINUTE;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Day {
    /// Local date, YYYY-MM-DD.
    pub date: String,
    /// [start, end) in epoch ms: local midnight to the next.
    pub start: i64,
    pub end: i64,
    pub count: usize,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    /// Time covered by readings, in ms.
    pub measured_ms: i64,
    /// Time in each of the metric's bands, in ms (empty when it has none).
    pub band_ms: Vec<i64>,
    /// Time covered by each receiver's readings: (phone id, or None for the
    /// desktop; ms), in order of first appearance.
    pub receiver_ms: Vec<(Option<i64>, i64)>,
}

/// Local midnight starting `date`, in epoch ms. Where midnight doesn't exist
/// (a DST jump at 00:00) it is the first instant of the day.
pub fn midnight<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> i64 {
    let mut t = date.and_hms_opt(0, 0, 0).expect("midnight");
    for _ in 0..4 {
        if let Some(dt) = tz.from_local_datetime(&t).earliest() {
            return dt.timestamp_millis();
        }
        t += chrono::Duration::minutes(30);
    }
    tz.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight")).timestamp_millis()
}

/// The local days from `first` to `last` inclusive, as (date, start, end).
pub fn days<Tz: TimeZone>(tz: &Tz, first: NaiveDate, last: NaiveDate) -> Vec<(NaiveDate, i64, i64)> {
    let mut out = Vec::new();
    let mut d = first;
    while d <= last {
        let Some(next) = d.succ_opt() else { break };
        out.push((d, midnight(tz, d), midnight(tz, next)));
        d = next;
    }
    out
}

/// Summarizes `values` (time, value, phone id; oldest first) per day. Days
/// without readings are left out.
pub fn summarize(metric: Metric, values: &[(i64, f64, Option<i64>)], days: &[(NaiveDate, i64, i64)]) -> Vec<Day> {
    let bands = metric.bands();
    let mut out = Vec::new();
    let mut i = 0;
    for &(date, start, end) in days {
        while i < values.len() && values[i].0 < start {
            i += 1;
        }
        let first = i;
        while i < values.len() && values[i].0 < end {
            i += 1;
        }
        let slice = &values[first..i];
        if slice.is_empty() {
            continue;
        }
        let mut day = Day {
            date: date.format("%Y-%m-%d").to_string(),
            start,
            end,
            count: slice.len(),
            avg: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            measured_ms: 0,
            band_ms: vec![0; bands.len()],
            receiver_ms: Vec::new(),
        };
        let mut sum = 0.0;
        for (k, &(t, v, phone)) in slice.iter().enumerate() {
            sum += v;
            day.min = day.min.min(v);
            day.max = day.max.max(v);
            let w = weight(values, first + k, t);
            day.measured_ms += w;
            match day.receiver_ms.iter_mut().find(|(p, _)| *p == phone) {
                Some((_, ms)) => *ms += w,
                None => day.receiver_ms.push((phone, w)),
            }
            if let Some(b) = bands.iter().position(|b| v <= b.up_to) {
                day.band_ms[b] += w;
            }
        }
        day.avg = sum / slice.len() as f64;
        out.push(day);
    }
    out
}

/// How long the reading at `i` stands for: until the next reading, or as long
/// as the gap before it when it is the last.
fn weight(values: &[(i64, f64, Option<i64>)], i: usize, t: i64) -> i64 {
    let gap = match (values.get(i + 1), i.checked_sub(1).and_then(|p| values.get(p))) {
        (Some(&(next, ..)), _) => next - t,
        (None, Some(&(prev, ..))) => t - prev,
        (None, None) => MINUTE,
    };
    gap.clamp(0, MAX_WEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn days_run_from_local_midnight() {
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        let d = days(&tz, date("2026-11-24"), date("2026-11-25"));
        assert_eq!(d.len(), 2);
        // 2026-11-24 00:00 at UTC-5 is 05:00 UTC.
        assert_eq!(d[0].1, chrono::Utc.with_ymd_and_hms(2026, 11, 24, 5, 0, 0).unwrap().timestamp_millis());
        assert_eq!(d[0].2, d[1].1);
        assert_eq!(d[1].2 - d[1].1, 24 * 3_600_000);
    }

    #[test]
    fn summarizes_time_in_each_band() {
        let tz = FixedOffset::east_opt(0).unwrap();
        let ds = days(&tz, date("2026-01-01"), date("2026-01-03"));
        let start = ds[0].1;
        // Three readings a minute apart, then a long gap, all on day one; none on day two.
        // The last two came from phone 4.
        let values = [
            (start, 700.0, None),
            (start + MINUTE, 900.0, None),
            (start + 2 * MINUTE, 1200.0, Some(4)),
            (start + 3 * 3_600_000, 2000.0, Some(4)),
        ];
        let out = summarize(Metric::Co2, &values, &ds);
        assert_eq!(out.len(), 1);
        let d = &out[0];
        assert_eq!(d.date, "2026-01-01");
        assert_eq!(d.count, 4);
        assert_eq!((d.min, d.max, d.avg), (700.0, 2000.0, 1200.0));
        // Good 1 min, Moderate 1 min, Poor capped at 10 min, High as long as the gap before (capped).
        assert_eq!(d.band_ms, vec![MINUTE, MINUTE, MAX_WEIGHT, MAX_WEIGHT]);
        assert_eq!(d.measured_ms, 2 * MINUTE + 2 * MAX_WEIGHT);
        assert_eq!(d.receiver_ms, vec![(None, 2 * MINUTE), (Some(4), 2 * MAX_WEIGHT)]);
    }

    #[test]
    fn metrics_without_bands_still_summarize() {
        let tz = FixedOffset::east_opt(0).unwrap();
        let ds = days(&tz, date("2026-01-01"), date("2026-01-01"));
        let out = summarize(Metric::Temperature, &[(ds[0].1 + 5, 21.5, None)], &ds);
        assert_eq!(out[0].band_ms, Vec::<i64>::new());
        assert_eq!(out[0].measured_ms, MINUTE);
    }
}
