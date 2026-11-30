//! Metrics, health bands and units. The tables come from `shared/spec.json`
//! (see `spec.rs`), shared with Go Live's `Reading.kt` and `Units.kt`; the
//! shared cases in `shared/vectors` hold both to the same results.

use crate::bthome::Units;
use crate::spec::{self, MetricSpec};

/// Status levels, in the order of the US EPA AQI colours (green to maroon),
/// and of `levels` in the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    Moderate,
    Poor,
    Bad,
    VeryBad,
    Hazardous,
}

const _: () = assert!(spec::LEVEL_KEYS.len() == 6, "spec.json's levels must match Level");

impl Level {
    #[cfg(test)]
    pub const ALL: [Level; 6] = [Level::Good, Level::Moderate, Level::Poor, Level::Bad, Level::VeryBad, Level::Hazardous];

    pub fn key(self) -> &'static str {
        spec::LEVEL_KEYS[self as usize]
    }

    pub fn rgb(self) -> [u8; 3] {
        spec::LEVEL_RGB[self as usize]
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb();
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

/// A band covers values up to and including `up_to`. `range` is how it reads
/// in a health-ranges table (in the metric's unit), and `aqi` its US AQI span
/// where the band is an AQI category.
pub struct Band {
    pub up_to: f64,
    pub level: Level,
    pub label: &'static str,
    pub range: &'static str,
    pub aqi: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Metric {
    Pm25,
    Pm1,
    Pm10,
    Co2,
    Temperature,
    Humidity,
    Battery,
}

const _: () = assert!(spec::METRICS.len() == 7, "spec.json's metrics must match Metric");

impl Metric {
    /// In Go Live's display order, which is the spec's.
    pub const ALL: [Metric; 7] = [
        Metric::Pm25,
        Metric::Pm1,
        Metric::Pm10,
        Metric::Co2,
        Metric::Temperature,
        Metric::Humidity,
        Metric::Battery,
    ];

    fn spec(self) -> &'static MetricSpec {
        &spec::METRICS[self as usize]
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    /// Stable name: the database column, the API's metric parameter.
    pub fn key(self) -> &'static str {
        self.spec().key
    }

    pub fn from_key(key: &str) -> Option<Metric> {
        Metric::ALL.into_iter().find(|m| m.key() == key)
    }

    /// Short form for the top bar. A narrow no-break space ties the unit to
    /// its number, so name, number and unit read as one group. Temperature,
    /// humidity and battery go without a name: their icons say what they are.
    pub fn format_short(self, value: f64, units: Units) -> String {
        const NARROW: char = '\u{202F}';
        let number = self.format(value, units);
        match self {
            Metric::Temperature => format!("{number}{}", self.unit(units)),
            Metric::Humidity | Metric::Battery => format!("{number}%"),
            Metric::Pm25 if units.pm_us_aqi => format!("AQI {number}"),
            _ => format!("{} {number}{NARROW}{}", self.label(), self.unit(units)),
        }
    }

    pub fn base_unit(self) -> &'static str {
        self.spec().unit
    }

    pub fn decimals(self) -> usize {
        self.spec().decimals
    }

    pub fn bands(self) -> &'static [Band] {
        self.spec().bands
    }

    /// Explains the health ranges; None for metrics without them.
    pub fn guidance(self) -> Option<&'static str> {
        self.spec().guidance
    }

    pub fn band(self, value: f64) -> Option<&'static Band> {
        self.bands().iter().find(|b| value <= b.up_to)
    }

    /// True when values show as US AQI instead of µg/m³.
    fn shows_us_aqi(self, units: Units) -> bool {
        self == Metric::Pm25 && units.pm_us_aqi
    }

    pub fn unit(self, units: Units) -> &'static str {
        if self == Metric::Temperature && units.fahrenheit {
            "°F"
        } else if self.shows_us_aqi(units) {
            "US AQI"
        } else {
            self.base_unit()
        }
    }

    /// Converts a received value (°C, µg/m³) to the unit shown.
    pub fn display(self, value: f64, units: Units) -> f64 {
        if self == Metric::Temperature && units.fahrenheit {
            value * 9.0 / 5.0 + 32.0
        } else if self.shows_us_aqi(units) {
            aqi_from_pm25(value) as f64
        } else {
            value
        }
    }

    /// The number as shown, without the unit. Halves round away from zero, as
    /// in Go Live (Rust's own formatting would round 23.45 down to 23.4).
    pub fn format(self, value: f64, units: Units) -> String {
        let d = self.decimals();
        let scale = 10f64.powi(d as i32);
        let v = (self.display(value, units) * scale).round() / scale;
        format!("{:.*}", d, if v == 0.0 { 0.0 } else { v })
    }

    /// The number and unit, for one-line summaries.
    pub fn format_with_unit(self, value: f64, units: Units) -> String {
        let u = self.unit(units);
        if u.starts_with('°') || u == "%" {
            format!("{}{u}", self.format(value, units))
        } else {
            format!("{} {u}", self.format(value, units))
        }
    }
}

/// US AQI from PM2.5, as the Go computes it (the spec's `aqi_pm25` segments:
/// pm high, aqi low, aqi high, pm low, pm from), truncated like the firmware.
pub fn aqi_from_pm25(pm: f64) -> i32 {
    if pm.is_nan() || pm < 0.0 {
        return 0;
    }
    for [pm_high, aqi_low, aqi_high, pm_low, pm_from] in spec::AQI_PM25 {
        if pm <= pm_high {
            return ((aqi_high - aqi_low) / (pm_high - pm_low) * (pm - pm_from) + aqi_low) as i32;
        }
    }
    500
}

/// Decides which broadcasts are new measurements. During Portable Sleep the Go
/// rebroadcasts its last measurement under the same packet id at every connect
/// window, and while awake it repeats each one several times a second.
#[derive(Default)]
pub struct ReadingFilter {
    last: Option<(u8, f64)>,
}

impl ReadingFilter {
    /// The same packet id after this long is a new measurement (the id wraps at 256).
    const REPEAT_GAP_S: f64 = spec::REPEAT_GAP_MS as f64 / 1000.0;

    /// True when this broadcast is a new measurement; remembers it if so.
    pub fn accept(&mut self, packet_id: u8, time_s: f64) -> bool {
        let is_new = match self.last {
            Some((id, t)) => id != packet_id || time_s - t > Self::REPEAT_GAP_S,
            None => true,
        };
        if is_new {
            self.last = Some((packet_id, time_s));
        }
        is_new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_in_the_chosen_units() {
        let imperial = Units { fahrenheit: true, pm_us_aqi: true };
        assert_eq!(Metric::Temperature.format_with_unit(23.46, Units::default()), "23.5°C");
        assert_eq!(Metric::Temperature.format_with_unit(23.46, imperial), "74.2°F");
        assert_eq!(Metric::Pm25.format_with_unit(13.0, imperial), "58 US AQI");
        assert_eq!(Metric::Pm25.format_with_unit(13.0, Units::default()), "13 µg/m³");
        assert_eq!(Metric::Pm10.format_with_unit(13.0, imperial), "13 µg/m³");
        assert_eq!(Metric::Humidity.format_with_unit(46.0, imperial), "46%");
        assert_eq!(Metric::Pm25.format_short(13.0, imperial), "AQI 58");
        assert_eq!(Metric::Pm25.format_short(13.0, Units::default()), "PM2.5 13\u{202F}µg/m³");
        assert_eq!(Metric::Co2.format_short(716.0, imperial), "CO₂ 716\u{202F}ppm");
        assert_eq!(Metric::Battery.format_short(44.0, imperial), "44%");
        assert_eq!(Metric::Temperature.format_short(23.46, imperial), "74.2°F");
    }

    #[test]
    fn keys_round_trip() {
        for m in Metric::ALL {
            assert_eq!(Metric::from_key(m.key()), Some(m));
        }
    }

}
