//! CSV in Go Live's export format (`Csv.kt`), so exports from the phone and
//! from the server are interchangeable. Imports also take Go Live desktop's
//! `readings.csv`. Columns are found by name, so their order doesn't matter,
//! and the server's extra `receiver` column is ignored on the way back in.

use chrono::{DateTime, Local, TimeZone};

use crate::db::Reading;

pub const HEADER: &str =
    "time,time_ms,device,packet_id,pm25_ugm3,co2_ppm,temperature_c,humidity_pct,pm1_ugm3,pm10_ugm3,battery_pct,rssi_dbm";

/// A text field, quoted when it holds a comma, quote or line break.
pub fn field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

fn number(v: Option<f64>) -> String {
    match v {
        None => String::new(),
        Some(v) if v.fract() == 0.0 && v.is_finite() && v.abs() < 1e15 => (v as i64).to_string(),
        Some(v) => v.to_string(),
    }
}

/// One line, without the newline, with the time in the zone `tz`.
pub fn row<Tz: TimeZone>(r: &Reading, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let time = tz
        .timestamp_millis_opt(r.time / 1000 * 1000)
        .single()
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
        .unwrap_or_default();
    [
        time,
        r.time.to_string(),
        r.device.clone(),
        r.packet_id.to_string(),
        number(r.pm25),
        number(r.co2),
        number(r.temperature),
        number(r.humidity),
        number(r.pm1),
        number(r.pm10),
        number(r.battery),
        r.rssi.map(|v| v.to_string()).unwrap_or_default(),
    ]
    .join(",")
}

pub fn local_row(r: &Reading) -> String {
    row(r, &Local)
}

/// What an import found.
#[derive(Debug, Default)]
pub struct Parsed {
    pub readings: Vec<Reading>,
    /// Lines that couldn't be read: (line number, why).
    pub errors: Vec<(usize, String)>,
}

/// Column positions, from the header.
struct Columns {
    time_ms: Option<usize>,
    time: Option<usize>,
    device: usize,
    packet_id: Option<usize>,
    pm25: Option<usize>,
    co2: Option<usize>,
    temperature: Option<usize>,
    humidity: Option<usize>,
    pm1: Option<usize>,
    pm10: Option<usize>,
    battery: Option<usize>,
    rssi: Option<usize>,
}

impl Columns {
    fn from_header(header: &str) -> Result<Columns, String> {
        let names: Vec<String> = header.split(',').map(|s| s.trim().trim_start_matches('\u{feff}').to_lowercase()).collect();
        let find = |options: &[&str]| names.iter().position(|n| options.contains(&n.as_str()));
        let c = Columns {
            time_ms: find(&["time_ms"]),
            time: find(&["time"]),
            device: find(&["device", "address"]).ok_or("no device column")?,
            packet_id: find(&["packet_id"]),
            pm25: find(&["pm25_ugm3", "pm25"]),
            co2: find(&["co2_ppm", "co2"]),
            temperature: find(&["temperature_c", "temperature"]),
            humidity: find(&["humidity_pct", "humidity"]),
            pm1: find(&["pm1_ugm3", "pm1"]),
            pm10: find(&["pm10_ugm3", "pm10"]),
            battery: find(&["battery_pct", "battery"]),
            rssi: find(&["rssi_dbm", "rssi"]),
        };
        if c.time_ms.is_none() && c.time.is_none() {
            return Err("no time column".into());
        }
        Ok(c)
    }
}

/// Epoch ms from a time field: epoch ms, epoch seconds, or ISO 8601 with an offset.
fn parse_time(s: &str) -> Option<i64> {
    if let Ok(n) = s.parse::<f64>() {
        // Before 1973 in ms is after 5000 AD in seconds.
        return Some(if n.abs() < 1e11 { (n * 1000.0).round() as i64 } else { n.round() as i64 });
    }
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}

fn parse_line(c: &Columns, line: &str) -> Result<Reading, String> {
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let get = |i: Option<usize>| i.and_then(|i| fields.get(i).copied()).filter(|s| !s.is_empty());
    let num = |i: Option<usize>, name: &str| -> Result<Option<f64>, String> {
        get(i).map(|s| s.parse::<f64>().map_err(|_| format!("bad {name} {s:?}"))).transpose()
    };
    let time = get(c.time_ms)
        .or(get(c.time))
        .ok_or("no time")
        .and_then(|s| parse_time(s).ok_or("bad time"))?;
    let device = get(Some(c.device)).ok_or("no device")?.to_uppercase();
    Ok(Reading {
        time,
        device,
        packet_id: num(c.packet_id, "packet_id")?.map_or(0, |v| v as i64),
        pm25: num(c.pm25, "pm25")?,
        co2: num(c.co2, "co2")?,
        temperature: num(c.temperature, "temperature")?,
        humidity: num(c.humidity, "humidity")?,
        pm1: num(c.pm1, "pm1")?,
        pm10: num(c.pm10, "pm10")?,
        battery: num(c.battery, "battery")?,
        rssi: num(c.rssi, "rssi")?.map(|v| v as i64),
        phone_id: None,
    })
}

/// Reads a whole CSV file. Fails only when the header isn't usable; bad lines
/// are reported in `errors` and skipped.
pub fn parse(text: &str) -> Result<Parsed, String> {
    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty());
    let (_, header) = lines.next().ok_or("the file is empty")?;
    let columns = Columns::from_header(header)?;
    let mut out = Parsed::default();
    for (n, line) in lines {
        match parse_line(&columns, line) {
            Ok(r) => out.readings.push(r),
            Err(e) => out.errors.push((n + 1, e)),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn sample() -> Reading {
        Reading {
            time: 1_792_000_000_123,
            device: "10:BD:A3:E5:10:1A".into(),
            packet_id: 7,
            pm25: Some(13.0),
            co2: Some(615.0),
            temperature: Some(-5.25),
            humidity: Some(46.0),
            pm1: Some(8.0),
            pm10: None,
            battery: Some(87.0),
            rssi: Some(-67),
            phone_id: None,
        }
    }

    #[test]
    fn writes_go_live_format() {
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(
            row(&sample(), &tz),
            "2026-10-14T12:46:40-05:00,1792000000123,10:BD:A3:E5:10:1A,7,13,615,-5.25,46,8,,87,-67"
        );
    }

    #[test]
    fn round_trips_through_an_export() {
        let text = format!("{HEADER}\n{}\n", row(&sample(), &Local));
        let parsed = parse(&text).unwrap();
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        assert_eq!(parsed.readings, vec![sample()]);
    }

    #[test]
    fn reads_go_live_desktop_csv() {
        let text = "time,address,packet_id,pm1,pm25,pm10,co2,temperature,humidity,battery\n\
                    1792000000,10:bd:a3:e5:10:1a,7,8,13,,615,23.46,46,87\n";
        let r = &parse(text).unwrap().readings[0];
        assert_eq!(r.time, 1_792_000_000_000);
        assert_eq!(r.device, "10:BD:A3:E5:10:1A");
        assert_eq!((r.pm1, r.pm10, r.temperature), (Some(8.0), None, Some(23.46)));
    }

    #[test]
    fn reports_bad_lines_and_keeps_the_rest() {
        let text = format!("{HEADER}\nnope,,,\n{}\n", row(&sample(), &Local));
        let parsed = parse(&text).unwrap();
        assert_eq!(parsed.readings.len(), 1);
        assert_eq!(parsed.errors[0].0, 2);
        assert!(parse("a,b\n1,2").is_err());
        assert!(parse("").is_err());
    }
}
