//! BTHome v2 decoder for the AirGradient Go broadcast (https://bthome.io/format/).
//!
//! Mirrors `Bthome.kt` in Go Live (sh.kizer.golive), which follows the
//! firmware's products/go/main/go_bthome.cpp. The Go sends PM10 as 0x0E and,
//! since BTHome has no PM1.0 object, PM1.0 (µg/m³) as a uint16 count (0x3D).
//! Firmware before PM10 also sent the NOx index as a uint32 count (0x3E); it is
//! still parsed so those packets decode, then dropped.

/// Service data UUID 0xFCD2, as BlueZ names it.
pub const SERVICE_UUID: &str = "0000fcd2-0000-1000-8000-00805f9b34fb";

const DEVICE_INFO_ENCRYPTED: u8 = 0x01;
const DEVICE_INFO_TRIGGER: u8 = 0x04;
const DEVICE_INFO_VERSION_SHIFT: u8 = 5;
const VERSION: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    PacketId,
    Battery,
    Temperature,
    Humidity,
    Pressure,
    Voltage,
    Pm25,
    Pm10,
    Co2,
    Pm1,
    Nox,
}

struct Spec {
    field: Field,
    length: usize,
    signed: bool,
    scale: f64,
}

/// Unknown ids end decoding because their length is unknown.
fn spec(id: u8) -> Option<Spec> {
    let (field, length, signed, scale) = match id {
        0x00 => (Field::PacketId, 1, false, 1.0),
        0x01 => (Field::Battery, 1, false, 1.0),
        0x02 => (Field::Temperature, 2, true, 0.01),
        0x03 => (Field::Humidity, 2, false, 0.01),
        0x04 => (Field::Pressure, 3, false, 0.01),
        0x0C => (Field::Voltage, 2, false, 0.001),
        0x0D => (Field::Pm25, 2, false, 1.0),
        0x0E => (Field::Pm10, 2, false, 1.0),
        0x12 => (Field::Co2, 2, false, 1.0),
        0x2E => (Field::Humidity, 1, false, 1.0),
        0x3D => (Field::Pm1, 2, false, 1.0),
        0x3E => (Field::Nox, 4, false, 1.0),
        _ => return None,
    };
    Some(Spec { field, length, signed, scale })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packet {
    pub packet_id: Option<u8>,
    pub battery: Option<f64>,
    pub temperature: Option<f64>,
    pub humidity: Option<f64>,
    pub pm1: Option<f64>,
    pub pm25: Option<f64>,
    pub pm10: Option<f64>,
    pub co2: Option<f64>,
    pub trigger: bool,
    pub truncated: bool,
}

impl Packet {
    /// The Go always sends CO2 or PM; other BTHome sensors rarely do.
    pub fn looks_like_go(&self) -> bool {
        self.co2.is_some() || self.pm1.is_some() || self.pm10.is_some()
    }
}

/// Decode BTHome service data: the bytes after the 0xFCD2 UUID, starting at
/// the device info byte (what BlueZ puts in `ServiceData`). None when the data
/// is not unencrypted BTHome v2.
pub fn decode(bytes: &[u8]) -> Option<Packet> {
    let info = *bytes.first()?;
    if info >> DEVICE_INFO_VERSION_SHIFT != VERSION || info & DEVICE_INFO_ENCRYPTED != 0 {
        return None;
    }

    let mut p = Packet { trigger: info & DEVICE_INFO_TRIGGER != 0, ..Default::default() };
    let mut at = 1;
    while at < bytes.len() {
        let Some(spec) = spec(bytes[at]).filter(|s| at + 1 + s.length <= bytes.len()) else {
            p.truncated = true;
            break;
        };
        let mut raw: i64 = 0;
        for i in (0..spec.length).rev() {
            raw = (raw << 8) | bytes[at + 1 + i] as i64;
        }
        if spec.signed && raw >= 1 << (8 * spec.length - 1) {
            raw -= 1 << (8 * spec.length);
        }
        let value = if spec.scale == 1.0 {
            raw as f64
        } else {
            (raw as f64 * spec.scale * 1000.0).round() / 1000.0
        };
        let slot = match spec.field {
            Field::PacketId => {
                p.packet_id = Some(raw as u8);
                None
            }
            Field::Battery => Some(&mut p.battery),
            Field::Temperature => Some(&mut p.temperature),
            Field::Humidity => Some(&mut p.humidity),
            Field::Pm25 => Some(&mut p.pm25),
            Field::Pm10 => Some(&mut p.pm10),
            Field::Co2 => Some(&mut p.co2),
            Field::Pm1 => Some(&mut p.pm1),
            Field::Pressure | Field::Voltage | Field::Nox => None,
        };
        if let Some(slot) = slot {
            *slot = Some(value);
        }
        at += 1 + spec.length;
    }
    Some(p)
}

/// The Go's display units, from manufacturer data (company id 0xFFFF) in its
/// scan response: version, flags. See products/go/docs/ble_service.md,
/// "Units Scan Response", in jaredkzr/firmware-core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Units {
    pub fahrenheit: bool,
    pub pm_us_aqi: bool,
}

/// Manufacturer data company id in the scan response (no company id assigned).
pub const UNITS_COMPANY_ID: u16 = 0xFFFF;

impl Units {
    const VERSION: u8 = 1;
    const FLAG_FAHRENHEIT: u8 = 0x01;
    const FLAG_PM_US_AQI: u8 = 0x02;

    /// Decodes the manufacturer data after the company id. None for anything else.
    pub fn decode(bytes: &[u8]) -> Option<Units> {
        match bytes {
            [Self::VERSION, flags, ..] => Some(Units {
                fahrenheit: flags & Self::FLAG_FAHRENHEIT != 0,
                pm_us_aqi: flags & Self::FLAG_PM_US_AQI != 0,
            }),
            _ => None,
        }
    }
}

// Tested by shared/vectors/bthome.json (see vectors.rs), from
// products/go/tests/go_bthome.tests.cpp in jaredkzr/firmware-core.
