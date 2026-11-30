//! What the dashboard hears as it happens: new readings, device updates and
//! the scanner's state, fanned out to every open page over SSE.

use std::sync::Mutex;

use serde::Serialize;
use tokio::sync::broadcast;

use crate::ble::Status;
use crate::db::{Device, Phone, Reading};

#[derive(Clone, Debug, Serialize)]
pub struct Scanner {
    /// starting, scanning, off or error.
    pub state: &'static str,
    pub detail: String,
}

impl From<&Status> for Scanner {
    fn from(s: &Status) -> Scanner {
        let (state, detail) = match s {
            Status::Starting => ("starting", "Starting the Bluetooth scan".to_string()),
            Status::Scanning { adapter } => ("scanning", format!("Listening on {adapter}")),
            Status::BluetoothOff => ("off", "Bluetooth is off".to_string()),
            Status::Error(e) => ("error", e.clone()),
        };
        Scanner { state, detail }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Reading(Reading),
    Device(Device),
    Scanner(Scanner),
    /// A paired phone changed: it synced, or was paired, renamed or removed.
    Phone(Phone),
}

pub struct Live {
    tx: broadcast::Sender<Event>,
    scanner: Mutex<Scanner>,
}

impl Live {
    pub fn new() -> Live {
        Live {
            tx: broadcast::channel(256).0,
            scanner: Mutex::new(Scanner { state: "off", detail: "Not scanning".into() }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// Sends to every open page; nobody listening is fine.
    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    pub fn scanner(&self) -> Scanner {
        self.scanner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_scanner(&self, s: Scanner) {
        *self.scanner.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
        self.send(Event::Scanner(s));
    }
}
