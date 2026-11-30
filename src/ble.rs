//! Listens for BTHome broadcasts through BlueZ over D-Bus. Never connects, so
//! the Go keeps sleeping between measurements in Portable Sleep.
//!
//! BlueZ only signals a device property when it changes, so a rebroadcast of
//! the same packet arrives as an RSSI change, if at all.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;

use crate::bthome::{self, Units};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub enum Status {
    Starting,
    Scanning { adapter: String },
    BluetoothOff,
    Error(String),
}

/// What changed on one device. Fields BlueZ didn't mention are None.
#[derive(Clone, Debug, Default)]
pub struct DeviceUpdate {
    pub address: String,
    pub name: Option<String>,
    pub rssi: Option<i16>,
    /// BTHome service data, from the device info byte on.
    pub service_data: Option<Vec<u8>>,
    pub units: Option<Units>,
    /// From BlueZ's device cache when we started, so of unknown age.
    pub cached: bool,
}

#[derive(Clone, Debug)]
pub enum Event {
    Status(Status),
    Device(DeviceUpdate),
}

type Props = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

/// Scans on a background thread for as long as the process runs, restarting
/// after Bluetooth errors. `wake` is called after every event.
pub fn spawn(tx: Sender<Event>, wake: impl Fn() + Send + 'static) {
    thread::spawn(move || {
        let send = |e: Event| {
            let ok = tx.send(e).is_ok();
            wake();
            ok
        };
        loop {
            if !send(Event::Status(Status::Starting)) {
                return;
            }
            match scan(&send) {
                Ok(Restart::Now) => continue,
                Ok(Restart::Quit) => return,
                Err(e) => {
                    if !send(Event::Status(Status::Error(e))) {
                        return;
                    }
                }
            }
            thread::sleep(RETRY);
        }
    });
}

enum Restart {
    Now,
    Quit,
}

fn scan(send: &dyn Fn(Event) -> bool) -> Result<Restart, String> {
    let conn = Connection::system().map_err(|e| format!("Can't reach the system bus: {e}"))?;
    // Subscribe before taking the snapshot so nothing falls in between.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BLUEZ)
        .map_err(|e| e.to_string())?
        .build();
    let signals = MessageIterator::for_match_rule(rule, &conn, Some(256)).map_err(|e| e.to_string())?;

    let objects: Objects = conn
        .call_method(Some(BLUEZ), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())
        .and_then(|m| m.body().deserialize())
        .map_err(|e| format!("BlueZ isn't running ({e})"))?;
    let (adapter, powered) = objects
        .iter()
        .filter_map(|(path, ifaces)| Some((path.as_str().to_owned(), bool_prop(ifaces.get(ADAPTER)?, "Powered"))))
        .min()
        .ok_or("No Bluetooth adapter")?;
    if !powered.unwrap_or(false) {
        if !send(Event::Status(Status::BluetoothOff)) {
            return Ok(Restart::Quit);
        }
    } else {
        start_discovery(&conn, &adapter)?;
        if !send(Event::Status(Status::Scanning { adapter: adapter.rsplit('/').next().unwrap_or_default().into() })) {
            return Ok(Restart::Quit);
        }
    }

    for (path, ifaces) in &objects {
        if let Some(update) = ifaces.get(DEVICE).and_then(|p| device_update(&adapter, path.as_str(), p, true))
            && !send(Event::Device(update))
        {
            return Ok(Restart::Quit);
        }
    }

    for msg in signals {
        let msg = msg.map_err(|e| e.to_string())?;
        let header = msg.header();
        let (Some(path), Some(member)) = (header.path(), header.member()) else { continue };
        let path = path.as_str();
        let event = match member.as_str() {
            "PropertiesChanged" => {
                let Ok((iface, changed, _)) = msg.body().deserialize::<(String, Props, Vec<String>)>() else {
                    continue;
                };
                if iface == ADAPTER && path == adapter {
                    match bool_prop(&changed, "Powered") {
                        // Discovery sessions end when the adapter powers off.
                        Some(true) => return Ok(Restart::Now),
                        Some(false) => Event::Status(Status::BluetoothOff),
                        None => continue,
                    }
                } else if iface == DEVICE {
                    match device_update(&adapter, path, &changed, false) {
                        Some(u) => Event::Device(u),
                        None => continue,
                    }
                } else {
                    continue;
                }
            }
            "InterfacesAdded" => {
                let Ok((obj, ifaces)) = msg.body().deserialize::<(OwnedObjectPath, HashMap<String, Props>)>() else {
                    continue;
                };
                if obj.as_str() == adapter && ifaces.contains_key(ADAPTER) {
                    // bluetoothd restarted, or the adapter came back.
                    return Ok(Restart::Now);
                }
                match ifaces.get(DEVICE).and_then(|p| device_update(&adapter, obj.as_str(), p, false)) {
                    Some(u) => Event::Device(u),
                    None => continue,
                }
            }
            "InterfacesRemoved" => {
                let Ok((obj, ifaces)) = msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>() else { continue };
                if obj.as_str() == adapter && ifaces.iter().any(|i| i == ADAPTER) {
                    return Err("The Bluetooth adapter went away".into());
                }
                continue;
            }
            _ => continue,
        };
        if !send(event) {
            return Ok(Restart::Quit);
        }
    }
    Err("Lost the connection to BlueZ".into())
}

/// Active LE discovery, so BlueZ also hears the Go's scan response (units).
fn start_discovery(conn: &Connection, adapter: &str) -> Result<(), String> {
    let filter: HashMap<&str, Value> =
        HashMap::from([("Transport", Value::from("le")), ("DuplicateData", Value::from(true))]);
    conn.call_method(Some(BLUEZ), adapter, Some(ADAPTER), "SetDiscoveryFilter", &(filter,))
        .map_err(|e| format!("Couldn't set the scan filter: {e}"))?;
    conn.call_method(Some(BLUEZ), adapter, Some(ADAPTER), "StartDiscovery", &())
        .map_err(|e| format!("Couldn't start scanning: {e}"))?;
    Ok(())
}

/// None unless the device is on our adapter and the properties say something
/// we use.
fn device_update(adapter: &str, path: &str, props: &Props, cached: bool) -> Option<DeviceUpdate> {
    let address = path.strip_prefix(adapter)?.strip_prefix("/dev_")?;
    if address.contains('/') {
        return None;
    }
    let u = DeviceUpdate {
        address: address.replace('_', ":"),
        name: props.get("Alias").or(props.get("Name")).and_then(|v| match inner(v) {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        }),
        rssi: props.get("RSSI").and_then(|v| match inner(v) {
            Value::I16(r) => Some(*r),
            _ => None,
        }),
        service_data: props.get("ServiceData").and_then(|v| {
            dict_entry(v, |k| matches!(k, Value::Str(s) if s.eq_ignore_ascii_case(bthome::SERVICE_UUID)))
        }),
        units: props
            .get("ManufacturerData")
            .and_then(|v| dict_entry(v, |k| matches!(k, Value::U16(id) if *id == bthome::UNITS_COMPANY_ID)))
            .and_then(|b| Units::decode(&b)),
        cached,
    };
    (u.name.is_some() || u.rssi.is_some() || u.service_data.is_some() || u.units.is_some()).then_some(u)
}

fn inner<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(boxed) => inner(boxed),
        other => other,
    }
}

fn bool_prop(props: &Props, name: &str) -> Option<bool> {
    match inner(props.get(name)?) {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

/// The byte-array value of the first dict entry whose key matches.
fn dict_entry(v: &Value, key: impl Fn(&Value) -> bool) -> Option<Vec<u8>> {
    let Value::Dict(dict) = inner(v) else { return None };
    let (_, value) = dict.iter().find(|(k, _)| key(inner(k)))?;
    let Value::Array(bytes) = inner(value) else { return None };
    bytes
        .inner()
        .iter()
        .map(|b| match inner(b) {
            Value::U8(b) => Some(*b),
            _ => None,
        })
        .collect()
}
