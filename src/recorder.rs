//! Turns scanner events into measurements to store: locks onto broadcasts that look like a Go, drops repeats of the
//! same packet, and ignores BlueZ's cached packets (of unknown age).

use std::collections::HashMap;

use crate::ble::DeviceUpdate;
use crate::bthome::{self, Units};
use crate::db::{Device, Reading};
use crate::metric::ReadingFilter;

/// How often "last heard" and RSSI are written for a device while nothing
/// else about it changes.
const DEVICE_WRITE_MS: i64 = 60_000;

#[derive(Default)]
struct Go {
    filter: ReadingFilter,
    rssi: Option<i16>,
    /// What was last written for the device, and when.
    written: Option<(Device, i64)>,
}

#[derive(Default)]
pub struct Recorder {
    gos: HashMap<String, Go>,
    /// Names and units seen before a device's first BTHome packet.
    names: HashMap<String, String>,
    units: HashMap<String, Units>,
}

/// What one scanner event means for the database.
#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub reading: Option<Reading>,
    pub device: Option<Device>,
}

impl Recorder {
    /// Remembers a stored measurement, so a rebroadcast of it after a restart
    /// isn't recorded again.
    pub fn seed(&mut self, r: &Reading) {
        let go = self.gos.entry(r.device.clone()).or_default();
        go.filter.accept(r.packet_id as u8, r.time as f64 / 1000.0);
    }

    pub fn apply(&mut self, u: DeviceUpdate, now_ms: i64) -> Output {
        if let Some(n) = &u.name {
            self.names.insert(u.address.clone(), n.clone());
        }
        if let Some(units) = u.units {
            self.units.insert(u.address.clone(), units);
        }
        let packet = u.service_data.as_deref().and_then(bthome::decode);
        if !self.gos.contains_key(&u.address) && !packet.as_ref().is_some_and(|p| p.looks_like_go()) {
            return Output::default();
        }
        let go = self.gos.entry(u.address.clone()).or_default();
        if u.rssi.is_some() {
            go.rssi = u.rssi;
        }
        let fresh = packet.filter(|_| !u.cached);

        let units = self.units.get(&u.address);
        let device = Device {
            address: u.address.clone(),
            name: self.names.get(&u.address).cloned(),
            fahrenheit: units.map(|u| u.fahrenheit),
            pm_us_aqi: units.map(|u| u.pm_us_aqi),
            last_seen: None,
            last_heard: fresh.as_ref().map(|_| now_ms),
            last_rssi: go.rssi.map(i64::from),
            correction: None,
        };
        let changed = go.written.as_ref().is_none_or(|(w, at)| {
            w.name != device.name
                || w.fahrenheit != device.fahrenheit
                || w.pm_us_aqi != device.pm_us_aqi
                || (device.last_heard.is_some() && now_ms - at >= DEVICE_WRITE_MS)
        });
        let device = changed.then(|| {
            go.written = Some((device.clone(), now_ms));
            device
        });

        let reading = fresh.and_then(|p| {
            let id = p.packet_id.unwrap_or(0);
            go.filter.accept(id, now_ms as f64 / 1000.0).then(|| Reading {
                time: now_ms,
                device: u.address.clone(),
                packet_id: id.into(),
                pm25: p.pm25,
                co2: p.co2,
                temperature: p.temperature,
                humidity: p.humidity,
                pm1: p.pm1,
                pm10: p.pm10,
                battery: p.battery,
                rssi: go.rssi.map(i64::from),
                phone_id: None,
            })
        });
        Output { reading, device }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO: &str = "10:BD:A3:E5:10:1A";
    // The firmware test vector: packet 7, CO2 615 and the rest.
    const PACKET: [u8; 22] = [
        0x40, 0x00, 0x07, 0x01, 0x57, 0x02, 0x2A, 0x09, 0x0D, 0x0D, 0x00, 0x0E, 0x12, 0x00, 0x12, 0x67, 0x02, 0x2E,
        0x2E, 0x3D, 0x08, 0x00,
    ];

    fn update(data: &[u8], cached: bool) -> DeviceUpdate {
        DeviceUpdate {
            address: GO.into(),
            rssi: Some(-60),
            service_data: Some(data.to_vec()),
            cached,
            ..Default::default()
        }
    }

    #[test]
    fn records_each_packet_once() {
        let mut rec = Recorder::default();
        let out = rec.apply(update(&PACKET, false), 1_000);
        let r = out.reading.unwrap();
        assert_eq!((r.packet_id, r.co2, r.temperature, r.rssi), (7, Some(615.0), Some(23.46), Some(-60)));
        assert!(out.device.is_some());
        // The same packet again a second later: no reading, and no device write yet.
        assert_eq!(rec.apply(update(&PACKET, false), 2_000), Output::default());
        // A minute on, the device's last-heard is refreshed.
        assert!(rec.apply(update(&PACKET, false), 62_000).device.is_some());
    }

    #[test]
    fn ignores_cached_packets_and_other_sensors() {
        let mut rec = Recorder::default();
        assert_eq!(rec.apply(update(&PACKET, true), 1_000).reading, None);
        let mut other = update(&[0x40, 0x00, 0x01, 0x02, 0x2A, 0x09], false);
        other.address = "AA:AA:AA:AA:AA:AA".into();
        assert_eq!(rec.apply(other, 1_000), Output::default());
    }

    #[test]
    fn seeded_packets_are_not_recorded_again() {
        let mut rec = Recorder::default();
        rec.seed(&Reading { time: 0, device: GO.into(), packet_id: 7, ..Default::default() });
        assert_eq!(rec.apply(update(&PACKET, false), 600_000).reading, None);
    }

    #[test]
    fn units_and_name_reach_the_device() {
        let mut rec = Recorder::default();
        rec.apply(
            DeviceUpdate {
                address: GO.into(),
                name: Some("AirGradient Go".into()),
                units: Some(Units { fahrenheit: true, pm_us_aqi: false }),
                ..Default::default()
            },
            0,
        );
        let d = rec.apply(update(&PACKET, false), 1_000).device.unwrap();
        assert_eq!(d.name.as_deref(), Some("AirGradient Go"));
        assert_eq!((d.fahrenheit, d.pm_us_aqi), (Some(true), Some(false)));
    }
}
