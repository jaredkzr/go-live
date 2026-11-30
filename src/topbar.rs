//! `golive-server tray`: the Go's latest readings in the GNOME top bar, read
//! from the server rather than from a scan of its own. An item's menu (or a double click) opens the dashboard in the browser.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Local;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::bthome::Units;
use crate::db::{Device, Reading};
use std::collections::HashMap;
use crate::metric::Metric;
use crate::tray::{Actions, Glyph, TopBar};

/// Held while the top bar runs, so a second one exits.
const BUS_NAME: &str = "sh.kizer.golive.Server.Tray";
/// How often to ask the server for the latest reading.
const POLL: Duration = Duration::from_secs(5);
/// How long to wait before trying the top bar again after it refused (ms).
const RETRY: i64 = 30_000;
/// A measurement older than this greys out the status dots (ms).
const STALE: i64 = 10 * 60_000;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct Latest {
    device: Device,
    reading: Reading,
}

#[derive(Deserialize)]
struct PhoneName {
    id: i64,
    name: String,
}

/// What the server last said.
#[derive(Default)]
struct Seen {
    latest: Option<Latest>,
    /// Paired phones' names by id, fetched when a reading names one we don't know.
    phones: HashMap<i64, String>,
    /// Set while the server can't be reached.
    error: Option<String>,
}

/// Runs until Quit top bar. `addr` is the server's host:port.
pub fn run(addr: String, metrics: Vec<Metric>) {
    let _name = match claim() {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            eprintln!("The Go Live top bar is already running.");
            return;
        }
        Err(e) => {
            eprintln!("Can't reach the session bus: {e}");
            std::process::exit(1);
        }
    };
    let url = format!("http://{addr}/");
    let quit = Arc::new(AtomicBool::new(false));
    let actions = Actions {
        open: Arc::new(move |token| {
            if let Some(mut child) = open(&url, token) {
                std::thread::spawn(move || child.wait());
            }
        }),
        quit: Arc::new({
            let quit = quit.clone();
            move || quit.store(true, Ordering::Relaxed)
        }),
    };

    let mut seen = Seen::default();
    let mut top_bar: Option<TopBar> = None;
    let mut last_attempt: Option<i64> = None;
    while !quit.load(Ordering::Relaxed) {
        let now = now_ms();
        poll(&addr, &mut seen);
        if top_bar.is_none() && last_attempt.is_none_or(|t| now - t > RETRY) {
            last_attempt = Some(now);
            match TopBar::new(&metrics, actions.clone()) {
                Ok(t) => top_bar = Some(t),
                Err(e) => eprintln!("{e}"),
            }
        }
        if let Some(t) = &mut top_bar {
            refresh(t, &seen, &metrics, now);
        }
        // Wait out the poll, but answer Quit promptly.
        for _ in 0..(POLL.as_millis() / 250) {
            if quit.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Opens `url` in the default browser, raising it with the click's XDG
/// activation token if there is one.
pub fn open(url: &str, token: Option<String>) -> Option<Child> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).env_remove("XDG_ACTIVATION_TOKEN");
    if let Some(t) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", t);
    }
    cmd.spawn().map_err(|e| eprintln!("Can't run xdg-open: {e}")).ok()
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

/// Owns the bus name, or None when another top bar has it.
fn claim() -> Result<Option<zbus::blocking::Connection>, String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let reply = conn
        .request_name_with_flags(BUS_NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())
        .map_err(|e| e.to_string())?;
    Ok(matches!(reply, zbus::fdo::RequestNameReply::PrimaryOwner).then_some(conn))
}

/// Brings `seen` up to date with the most recent Go's latest reading.
fn poll(addr: &str, seen: &mut Seen) {
    match get::<Vec<Latest>>(addr, "/api/latest") {
        Ok(list) => {
            if seen.error.take().is_some() {
                eprintln!("Reached the server at {addr}");
            }
            seen.latest = list.into_iter().max_by_key(|l| l.reading.time);
            let unknown = seen.latest.as_ref().and_then(|l| l.reading.phone_id).filter(|id| !seen.phones.contains_key(id));
            if unknown.is_some()
                && let Ok(phones) = get::<Vec<PhoneName>>(addr, "/api/phones")
            {
                seen.phones = phones.into_iter().map(|p| (p.id, p.name)).collect();
            }
        }
        Err(e) => {
            if seen.error.is_none() {
                eprintln!("Can't reach the server at {addr}: {e}");
            }
            *seen = Seen { error: Some(e), ..Seen::default() };
        }
    }
}

/// A GET to the server on this machine. HTTP/1.0, so the server closes the
/// connection after one plain (unchunked) body.
fn get<T: DeserializeOwned>(addr: &str, path: &str) -> Result<T, String> {
    let sock = addr.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let mut stream = TcpStream::connect_timeout(&sock, TIMEOUT).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    write!(stream, "GET {path} HTTP/1.0\r\nHost: {addr}\r\nAccept: application/json\r\n\r\n").map_err(|e| e.to_string())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).map_err(|e| e.to_string())?;
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no response")?;
    let head = String::from_utf8_lossy(&response[..split]);
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("{path}: HTTP {status}"));
    }
    serde_json::from_slice(&response[split + 4..]).map_err(|e| format!("{path}: {e}"))
}

/// Brings every item up to date with the latest Go.
fn refresh(top_bar: &mut TopBar, seen: &Seen, metrics: &[Metric], now: i64) {
    let latest = seen.latest.as_ref();
    let units = latest
        .map(|l| Units { fahrenheit: l.device.fahrenheit.unwrap_or(false), pm_us_aqi: l.device.pm_us_aqi.unwrap_or(false) })
        .unwrap_or_default();
    let fresh = latest.is_some_and(|l| now - l.reading.time < STALE);
    for &m in metrics {
        let value = latest.and_then(|l| l.reading.value(m));
        let label = value.map_or_else(|| "—".to_owned(), |v| m.format_short(v, units));
        let line = match (&seen.error, latest) {
            (Some(_), _) => Some("Can't reach golive-server".to_owned()),
            (None, Some(l)) => Some(heard_by(&l.reading, &seen.phones, now)),
            (None, None) => None,
        };
        top_bar.set(m, &label, glyph(m, value, fresh), line.into_iter().collect());
    }
}

/// Who heard the latest reading: "Heard here", or "Via Pixel 8, 4 min ago".
fn heard_by(r: &Reading, phones: &HashMap<i64, String>, now: i64) -> String {
    let Some(id) = r.phone_id else { return "Heard here".into() };
    let name = phones.get(&id).cloned().unwrap_or_else(|| format!("phone {id}"));
    let mins = (now - r.time).max(0) / 60_000;
    let ago = match mins {
        0 => "just now".to_owned(),
        m if m < 60 => format!("{m} min ago"),
        m if m < 48 * 60 => format!("{} h ago", m / 60),
        m => format!("{} d ago", m / (24 * 60)),
    };
    format!("Via {name}, {ago}")
}

/// The icon beside a reading: its band as a coloured dot where it has health
/// ranges, otherwise something that says what it measures.
fn glyph(m: Metric, value: Option<f64>, fresh: bool) -> Glyph {
    match m {
        Metric::Pm25 | Metric::Pm10 | Metric::Co2 => {
            Glyph::Dot(value.and_then(|v| m.band(v)).filter(|_| fresh).map(|b| b.level.rgb()))
        }
        Metric::Pm1 => Glyph::Ring,
        Metric::Temperature => Glyph::Thermometer,
        Metric::Humidity => Glyph::Droplet,
        Metric::Battery => {
            let tens = value.map_or(0.0, |v| (v / 10.0).round().clamp(0.0, 10.0) * 10.0);
            Glyph::Themed(format!("battery-level-{tens}-symbolic"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_who_heard_it() {
        let phones = HashMap::from([(3, "Pixel 8".to_string())]);
        let mut r = Reading { time: 0, ..Default::default() };
        assert_eq!(heard_by(&r, &phones, 0), "Heard here");
        r.phone_id = Some(3);
        assert_eq!(heard_by(&r, &phones, 4 * 60_000), "Via Pixel 8, 4 min ago");
        r.phone_id = Some(9);
        assert_eq!(heard_by(&r, &phones, 3 * 3_600_000), "Via phone 9, 3 h ago");
    }

    #[test]
    fn dots_follow_the_band_while_fresh() {
        assert_eq!(glyph(Metric::Co2, Some(500.0), true), Glyph::Dot(Some(Metric::Co2.band(500.0).unwrap().level.rgb())));
        assert_eq!(glyph(Metric::Co2, Some(500.0), false), Glyph::Dot(None));
        assert_eq!(glyph(Metric::Temperature, Some(21.0), true), Glyph::Thermometer);
    }
}
