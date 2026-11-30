//! Metrics, health bands and units. Mirrors Go Live's (sh.kizer.golive)
//! `Reading.kt` and `Units.kt`: keep them in step.

use crate::bthome::Units;

/// Status levels, in the order of the US EPA AQI colours (green to maroon).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    Moderate,
    Poor,
    Bad,
    VeryBad,
    Hazardous,
}

impl Level {
    pub fn key(self) -> &'static str {
        match self {
            Level::Good => "good",
            Level::Moderate => "moderate",
            Level::Poor => "poor",
            Level::Bad => "bad",
            Level::VeryBad => "very_bad",
            Level::Hazardous => "hazardous",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Level::Good => [0x0C, 0xA3, 0x0C],
            Level::Moderate => [0xFA, 0xB2, 0x19],
            Level::Poor => [0xEC, 0x83, 0x5A],
            Level::Bad => [0xD0, 0x3B, 0x3B],
            Level::VeryBad => [0x8F, 0x3F, 0x97],
            Level::Hazardous => [0x7E, 0x00, 0x23],
        }
    }
}

/// A band covers values up to and including `up_to`.
pub struct Band {
    pub up_to: f64,
    pub level: Level,
    pub label: &'static str,
}

const fn band(up_to: f64, level: Level, label: &'static str) -> Band {
    Band { up_to, level, label }
}

// US EPA (2024) AQI breakpoints, as in the firmware's aqi.cpp.
const PM25_BANDS: &[Band] = &[
    band(9.0, Level::Good, "Good"),
    band(35.4, Level::Moderate, "Moderate"),
    band(55.4, Level::Poor, "Unhealthy for sensitive"),
    band(125.4, Level::Bad, "Unhealthy"),
    band(225.4, Level::VeryBad, "Very unhealthy"),
    band(f64::MAX, Level::Hazardous, "Hazardous"),
];

// US EPA PM10 AQI breakpoints. The Go has no PM10 AQI, so values stay in µg/m³.
const PM10_BANDS: &[Band] = &[
    band(54.0, Level::Good, "Good"),
    band(154.0, Level::Moderate, "Moderate"),
    band(254.0, Level::Poor, "Unhealthy for sensitive"),
    band(354.0, Level::Bad, "Unhealthy"),
    band(424.0, Level::VeryBad, "Very unhealthy"),
    band(f64::MAX, Level::Hazardous, "Hazardous"),
];

const CO2_BANDS: &[Band] = &[
    band(800.0, Level::Good, "Good"),
    band(1000.0, Level::Moderate, "Moderate"),
    band(1500.0, Level::Poor, "Poor"),
    band(f64::MAX, Level::Bad, "High"),
];

const BATTERY_BANDS: &[Band] = &[
    band(10.0, Level::Bad, "Low"),
    band(25.0, Level::Moderate, "Getting low"),
    band(f64::MAX, Level::Good, "OK"),
];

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

impl Metric {
    /// In Go Live's display order.
    pub const ALL: [Metric; 7] = [
        Metric::Pm25,
        Metric::Pm1,
        Metric::Pm10,
        Metric::Co2,
        Metric::Temperature,
        Metric::Humidity,
        Metric::Battery,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Metric::Pm25 => "PM2.5",
            Metric::Pm1 => "PM1.0",
            Metric::Pm10 => "PM10",
            Metric::Co2 => "CO₂",
            Metric::Temperature => "Temperature",
            Metric::Humidity => "Humidity",
            Metric::Battery => "Battery",
        }
    }

    /// Stable name: the database column, the API's metric parameter.
    pub fn key(self) -> &'static str {
        match self {
            Metric::Pm25 => "pm25",
            Metric::Pm1 => "pm1",
            Metric::Pm10 => "pm10",
            Metric::Co2 => "co2",
            Metric::Temperature => "temperature",
            Metric::Humidity => "humidity",
            Metric::Battery => "battery",
        }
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
        match self {
            Metric::Pm25 | Metric::Pm1 | Metric::Pm10 => "µg/m³",
            Metric::Co2 => "ppm",
            Metric::Temperature => "°C",
            Metric::Humidity | Metric::Battery => "%",
        }
    }

    pub fn decimals(self) -> usize {
        if self == Metric::Temperature { 1 } else { 0 }
    }

    pub fn bands(self) -> &'static [Band] {
        match self {
            Metric::Pm25 => PM25_BANDS,
            Metric::Pm10 => PM10_BANDS,
            Metric::Co2 => CO2_BANDS,
            Metric::Battery => BATTERY_BANDS,
            // No official PM1.0 bands, so no status.
            Metric::Pm1 | Metric::Temperature | Metric::Humidity => &[],
        }
    }

    /// Explains the health ranges; None for metrics without them.
    pub fn guidance(self) -> Option<&'static str> {
        Some(match self {
            Metric::Pm25 => {
                "US EPA Air Quality Index categories (2024). They are defined on 24-hour averages, so a short \
                 spike is a smaller exposure than its category suggests. The WHO 2021 guideline is \
                 15 µg/m³ as a 24-hour average and 5 µg/m³ as an annual average."
            }
            Metric::Pm1 => {
                "There are no official health ranges for PM1.0. These finest particles are part of PM2.5, \
                 so the PM2.5 ranges are a conservative guide."
            }
            Metric::Pm10 => {
                "US EPA Air Quality Index categories, defined on 24-hour averages. The WHO 2021 guideline \
                 is 45 µg/m³ as a 24-hour average and 15 µg/m³ as an annual average."
            }
            Metric::Co2 => {
                "Indoor ventilation guidance, not a toxicity scale: outdoor air is about 420 ppm, and indoor \
                 CO₂ rises with exhaled air. Rooms above about 1000 ppm feel stuffy, and some studies find \
                 poorer concentration and decision-making there. The US workplace limit (OSHA) is 5000 ppm \
                 averaged over 8 hours."
            }
            _ => return None,
        })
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

    /// The number as shown, without the unit.
    pub fn format(self, value: f64, units: Units) -> String {
        format!("{:.*}", self.decimals(), self.display(value, units))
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

/// US AQI from PM2.5, as the Go computes it (airgradient-common aqi.cpp, 2024
/// EPA breakpoints). Mirrors the firmware's interpolation constants exactly,
/// including its use of 9.0 (not 9.1) as the second segment's starting
/// concentration. Segments: (pm high, aqi low, aqi high, pm low, pm from).
pub fn aqi_from_pm25(pm: f64) -> i32 {
    const SEGMENTS: [(f64, f64, f64, f64, f64); 6] = [
        (9.0, 0.0, 50.0, 0.0, 0.0),
        (35.4, 51.0, 100.0, 9.1, 9.0),
        (55.4, 101.0, 150.0, 35.5, 35.5),
        (125.4, 151.0, 200.0, 55.5, 55.5),
        (225.4, 201.0, 300.0, 125.5, 125.5),
        (325.4, 301.0, 500.0, 225.5, 225.5),
    ];
    if pm.is_nan() || pm < 0.0 {
        return 0;
    }
    for (pm_high, aqi_low, aqi_high, pm_low, pm_from) in SEGMENTS {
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
    const REPEAT_GAP_S: f64 = 30.0 * 60.0;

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
    fn aqi_matches_firmware_breakpoints() {
        assert_eq!(aqi_from_pm25(0.0), 0);
        assert_eq!(aqi_from_pm25(9.0), 50);
        assert_eq!(aqi_from_pm25(12.0), 56);
        assert_eq!(aqi_from_pm25(35.4), 100);
        assert_eq!(aqi_from_pm25(400.0), 500);
        assert_eq!(aqi_from_pm25(-1.0), 0);
    }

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

    #[test]
    fn bands_include_their_upper_bound() {
        assert_eq!(Metric::Co2.band(800.0).unwrap().level, Level::Good);
        assert_eq!(Metric::Co2.band(801.0).unwrap().level, Level::Moderate);
        assert!(Metric::Temperature.band(20.0).is_none());
    }

    #[test]
    fn filter_drops_repeats_until_the_gap() {
        let mut f = ReadingFilter::default();
        assert!(f.accept(5, 0.0));
        assert!(!f.accept(5, 60.0));
        assert!(f.accept(6, 61.0));
        assert!(f.accept(6, 61.0 + 31.0 * 60.0));
    }
}
