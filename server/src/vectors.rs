//! The shared cases in `shared/vectors`. Go Live's `VectorsTest.kt` runs the
//! same files, so the two receivers can't drift apart without failing a
//! build. The API's cases are in `api.rs`'s tests.

use std::path::Path;

use chrono::{FixedOffset, NaiveDate};
use serde_json::Value;

use crate::bthome::{self, Packet, Units};
use crate::db::{Receiver, Reading, Stored, tests::temp_db};
use crate::metric::{Level, Metric, ReadingFilter, aqi_from_pm25};
use crate::{csv, daily, pairing, spec, trend};

pub fn load(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../shared/vectors").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an integer: {v}"))
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn units(v: &Value) -> Units {
    Units { fahrenheit: v["fahrenheit"] == true, pm_us_aqi: v["pm_us_aqi"] == true }
}

/// A receiver as the vectors write it: "desktop" or a phone's server id.
fn phone_id(v: &Value) -> Option<i64> {
    if v == "desktop" { None } else { Some(int(v)) }
}

pub fn reading(v: &Value) -> Reading {
    Reading {
        time: int(&v["time"]),
        device: v["device"].as_str().unwrap().into(),
        packet_id: int(&v["packet_id"]),
        pm25: num(&v["pm25"]),
        co2: num(&v["co2"]),
        temperature: num(&v["temperature"]),
        humidity: num(&v["humidity"]),
        pm1: num(&v["pm1"]),
        pm10: num(&v["pm10"]),
        battery: num(&v["battery"]),
        rssi: v["rssi"].as_i64(),
        phone_id: None,
    }
}

#[test]
fn spec_matches_the_enums() {
    for (l, key) in Level::ALL.iter().zip(spec::LEVEL_KEYS) {
        assert_eq!(format!("{l:?}").to_lowercase(), key.replace('_', ""), "spec.json's levels are out of order");
    }
    for (m, s) in Metric::ALL.iter().zip(&spec::METRICS) {
        assert_eq!(format!("{m:?}").to_lowercase(), s.key, "spec.json's metrics are out of order");
    }
}

#[test]
fn bthome() {
    let v = load("bthome.json");
    for case in v["packets"].as_array().unwrap() {
        let name = &case["name"];
        let got = bthome::decode(&hex(case["hex"].as_str().unwrap()));
        let p = &case["packet"];
        if p.is_null() {
            assert_eq!(got, None, "{name}");
            continue;
        }
        let want = Packet {
            packet_id: p["packet_id"].as_u64().map(|v| v as u8),
            battery: num(&p["battery"]),
            temperature: num(&p["temperature"]),
            humidity: num(&p["humidity"]),
            pm1: num(&p["pm1"]),
            pm25: num(&p["pm25"]),
            pm10: num(&p["pm10"]),
            co2: num(&p["co2"]),
            trigger: p["trigger"] == true,
            truncated: p["truncated"] == true,
        };
        let got = got.unwrap_or_else(|| panic!("{name}: not decoded"));
        assert_eq!(got, want, "{name}");
        assert_eq!(got.looks_like_go(), case["looks_like_go"] == true, "{name}");
    }
    for case in v["units"].as_array().unwrap() {
        let want = if case["units"].is_null() { None } else { Some(units(&case["units"])) };
        assert_eq!(Units::decode(&hex(case["hex"].as_str().unwrap())), want, "{}", case["hex"]);
    }
}

#[test]
fn metrics() {
    let v = load("metrics.json");
    for case in v["bands"].as_array().unwrap() {
        let m = Metric::from_key(case["metric"].as_str().unwrap()).unwrap();
        let band = m.band(num(&case["value"]).unwrap());
        assert_eq!(band.map(|b| b.level.key()), case["level"].as_str(), "{case}");
        assert_eq!(band.map(|b| b.label), case["label"].as_str(), "{case}");
    }
    for case in v["aqi_pm25"].as_array().unwrap() {
        assert_eq!(aqi_from_pm25(num(&case[0]).unwrap()) as i64, int(&case[1]), "{case}");
    }
    for case in v["format"].as_array().unwrap() {
        let m = Metric::from_key(case["metric"].as_str().unwrap()).unwrap();
        let (value, u) = (num(&case["value"]).unwrap(), units(&case["units"]));
        assert_eq!(m.format(value, u), case["text"].as_str().unwrap(), "{case}");
        assert_eq!(m.format_with_unit(value, u), case["with_unit"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn buckets() {
    let v = load("buckets.json");
    for c in v["bucket_for"].as_array().unwrap() {
        assert_eq!(trend::bucket_for(int(&c[0])), int(&c[1]), "{c}");
    }
    for c in v["bucket_start"].as_array().unwrap() {
        assert_eq!(trend::bucket_start(int(&c[0]), int(&c[1]), int(&c[2])), int(&c[3]), "{c}");
    }
    for c in v["windows"].as_array().unwrap() {
        let w = trend::window_ending(int(&c["now"]), int(&c["span"]), int(&c["bucket"]), int(&c["offset"]));
        assert_eq!((w.from, w.to), (int(&c["from"]), int(&c["to"])), "{c}");
    }
    for c in v["gap"].as_array().unwrap() {
        assert_eq!(trend::gap_ms(int(&c[0])), int(&c[1]), "{c}");
    }
    for c in v["runs"].as_array().unwrap() {
        let gap = trend::gap_ms(int(&c["bucket"]));
        let mut runs: Vec<Vec<i64>> = Vec::new();
        for s in c["starts"].as_array().unwrap().iter().map(int) {
            match runs.last_mut() {
                Some(run) if s - run.last().unwrap() <= gap => run.push(s),
                _ => runs.push(vec![s]),
            }
        }
        let want: Vec<Vec<i64>> =
            c["runs"].as_array().unwrap().iter().map(|r| r.as_array().unwrap().iter().map(int).collect()).collect();
        assert_eq!(runs, want, "{c}");
    }
}

#[test]
fn filter() {
    for seq in load("filter.json")["sequences"].as_array().unwrap() {
        let mut f = ReadingFilter::default();
        for step in seq.as_array().unwrap() {
            let (id, time) = (int(&step[0]) as u8, int(&step[1]) as f64 / 1000.0);
            assert_eq!(f.accept(id, time), step[2] == true, "{seq} at {step}");
        }
    }
}

#[test]
fn dedup() {
    for case in load("dedup.json")["cases"].as_array().unwrap() {
        let name = &case["name"];
        let t = temp_db();
        for phone in ["One", "Two"] {
            t.db.write().add_phone(phone, phone, 0).unwrap();
        }
        let row = |v: &Value| Reading {
            time: int(&v["time"]),
            device: v["device"].as_str().unwrap().into(),
            packet_id: int(&v["packet_id"]),
            co2: Some(600.0),
            phone_id: phone_id(&v["receiver"]),
            ..Default::default()
        };
        for e in case["existing"].as_array().unwrap() {
            assert_eq!(t.db.write().insert(&row(e)).unwrap(), Stored::New, "{name}: setup");
        }
        let outcome = match t.db.write().insert(&row(&case["incoming"])).unwrap() {
            Stored::New => "new",
            Stored::Claimed => "claimed",
            Stored::Duplicate => "duplicate",
        };
        assert_eq!(outcome, case["outcome"], "{name}");
        let mut stored: Vec<(i64, i64, Option<i64>, String)> = t
            .db
            .read()
            .unwrap()
            .readings(None, Receiver::All, 0, i64::MAX, 100)
            .unwrap()
            .into_iter()
            .map(|r| (r.time, r.packet_id, r.phone_id, r.device))
            .collect();
        let want: Vec<(i64, i64, Option<i64>, String)> = case["stored"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (int(&v["time"]), int(&v["packet_id"]), phone_id(&v["receiver"]), v["device"].as_str().unwrap().into()))
            .collect();
        // Oldest first; rows at the same time by device.
        stored.sort_by(|a, b| (a.0, &a.3).cmp(&(b.0, &b.3)));
        assert_eq!(stored, want, "{name}");
    }
}

#[test]
fn daily() {
    let date = |v: &Value| NaiveDate::parse_from_str(v.as_str().unwrap(), "%Y-%m-%d").unwrap();
    for case in load("daily.json")["cases"].as_array().unwrap() {
        let name = &case["name"];
        let tz = FixedOffset::east_opt((int(&case["offset_ms"]) / 1000) as i32).unwrap();
        let days = daily::days(&tz, date(&case["first"]), date(&case["last"]));
        let values: Vec<(i64, f64, Option<i64>)> = case["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (int(&v[0]), num(&v[1]).unwrap(), v[2].as_i64()))
            .collect();
        let metric = Metric::from_key(case["metric"].as_str().unwrap()).unwrap();
        let got = serde_json::to_value(daily::summarize(metric, &values, &days)).unwrap();
        assert_eq!(got, case["days"], "{name}");
    }
}

#[test]
fn csv() {
    for case in load("csv.json")["rows"].as_array().unwrap() {
        let r = reading(&case["reading"]);
        let tz: FixedOffset = case["offset"].as_str().unwrap().parse().unwrap();
        let line = case["line"].as_str().unwrap();
        assert_eq!(csv::row(&r, &tz), line);
        // And back again.
        let parsed = csv::parse(&format!("{}\n{line}\n", spec::CSV_HEADER)).unwrap();
        assert_eq!(parsed.errors, vec![], "{line}");
        assert_eq!(parsed.readings, vec![r], "{line}");
    }
}

#[test]
fn pairing() {
    let v = load("pairing.json");
    for c in v["links"].as_array().unwrap() {
        let link =
            pairing::pair_url(c["server"].as_str().unwrap(), int(&c["id"]), c["name"].as_str().unwrap(), c["token"].as_str().unwrap());
        assert_eq!(link, c["link"].as_str().unwrap());
        let token = c["token"].as_str().unwrap();
        assert!(token.starts_with(spec::TOKEN_PREFIX) && token.len() == spec::TOKEN_PREFIX.len() + spec::TOKEN_HEX_DIGITS);
    }
    for c in v["names"].as_array().unwrap() {
        assert_eq!(pairing::clean_name(c[0].as_str().unwrap()).ok().as_deref(), c[1].as_str(), "{c}");
    }
    let token = pairing::new_token().unwrap();
    assert_eq!(token.len(), spec::TOKEN_PREFIX.len() + spec::TOKEN_HEX_DIGITS);
}
