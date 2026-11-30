//! Every measurement in one SQLite table, as in Go Live's `ReadingStore`: about
//! one row a minute, roughly 525k rows and 30 MB a year, which aggregates fast
//! enough on the time index that no roll-up tables are needed.
//!
//! One writer connection is shared behind a mutex (the recorder and the write
//! endpoints); every read opens its own connection, so a long export never
//! holds up the dashboard. WAL mode lets them run side by side.
//!
//! Each reading records its receiver: this machine's scanner (`phone_id`
//! NULL, "desktop") or a paired phone. A measurement is stored once; when the
//! desktop hears one a phone already sent, the desktop's copy takes its place.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::metric::Metric;
use crate::trend::{Bucket, Window};

/// Schema version, in `PRAGMA user_version`. Bump it with a step in `migrate`
/// for any schema change: the database holds years of readings.
const VERSION: i64 = 3;

/// Rows from different receivers are the same measurement when they share a
/// device and packet id this close together (the id wraps every ~4 h).
pub const DUPLICATE_WINDOW_MS: i64 = crate::spec::DUPLICATE_WINDOW_MS;

/// One measurement, in °C and µg/m³.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Epoch milliseconds.
    pub time: i64,
    pub device: String,
    pub packet_id: i64,
    pub pm25: Option<f64>,
    pub co2: Option<f64>,
    pub temperature: Option<f64>,
    pub humidity: Option<f64>,
    pub pm1: Option<f64>,
    pub pm10: Option<f64>,
    pub battery: Option<f64>,
    pub rssi: Option<i64>,
    /// The paired phone that sent it, or None for this machine's scanner.
    /// The server sets it on whatever it's sent, whatever the sender says.
    #[serde(default)]
    pub phone_id: Option<i64>,
}

impl Reading {
    pub fn value(&self, m: Metric) -> Option<f64> {
        match m {
            Metric::Pm25 => self.pm25,
            Metric::Pm1 => self.pm1,
            Metric::Pm10 => self.pm10,
            Metric::Co2 => self.co2,
            Metric::Temperature => self.temperature,
            Metric::Humidity => self.humidity,
            Metric::Battery => self.battery,
        }
    }
}

/// A Go the server knows of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub address: String,
    pub name: Option<String>,
    /// The Go's own display units, from its scan response.
    pub fahrenheit: Option<bool>,
    pub pm_us_aqi: Option<bool>,
    /// Time of the latest stored measurement, epoch ms.
    pub last_seen: Option<i64>,
    /// When the server last heard any broadcast from it, epoch ms.
    pub last_heard: Option<i64>,
    pub last_rssi: Option<i64>,
    /// The Go's own temperature correction, as a paired phone last read it
    /// (the Go applies it before broadcasting; this is for display).
    #[serde(default)]
    pub correction: Option<Correction>,
}

/// A Go's temperature correction: °C = raw × scale + intercept when custom.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    pub custom: bool,
    pub scale: f64,
    pub intercept: f64,
    /// When a phone read or wrote it, epoch ms.
    pub checked_at: i64,
}

const COLUMNS: &str = "time, device, packet_id, pm25, co2, temperature, humidity, pm1, pm10, battery, rssi, phone_id";

fn reading(row: &Row) -> rusqlite::Result<Reading> {
    Ok(Reading {
        time: row.get(0)?,
        device: row.get(1)?,
        packet_id: row.get(2)?,
        pm25: row.get(3)?,
        co2: row.get(4)?,
        temperature: row.get(5)?,
        humidity: row.get(6)?,
        pm1: row.get(7)?,
        pm10: row.get(8)?,
        battery: row.get(9)?,
        rssi: row.get(10)?,
        phone_id: row.get(11)?,
    })
}

/// Which receivers' readings a query covers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Receiver {
    #[default]
    All,
    /// This machine's scanner.
    Desktop,
    /// Any paired phone.
    Phones,
    Phone(i64),
}

impl Receiver {
    /// `all`, `desktop`, `phones` or a phone id; empty means all.
    pub fn parse(s: &str) -> Option<Receiver> {
        match s {
            "" | "all" => Some(Receiver::All),
            "desktop" => Some(Receiver::Desktop),
            "phones" => Some(Receiver::Phones),
            id => id.parse().ok().map(Receiver::Phone),
        }
    }

    /// A WHERE condition on `phone_id`; ids are integers, so inlining is safe.
    fn sql(self) -> String {
        match self {
            Receiver::All => "1".into(),
            Receiver::Desktop => "phone_id IS NULL".into(),
            Receiver::Phones => "phone_id IS NOT NULL".into(),
            Receiver::Phone(id) => format!("phone_id = {id}"),
        }
    }
}

/// A paired phone. Its token is kept only as a SHA-256 hash.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Phone {
    pub id: i64,
    pub name: String,
    pub paired_at: i64,
    /// When it last pushed readings, epoch ms.
    pub last_push: Option<i64>,
    /// Set when removed: its token no longer works, its readings stay.
    pub revoked_at: Option<i64>,
    /// Stored readings it was the receiver of (filled in by `phones`).
    pub readings: i64,
}

const PHONE_COLUMNS: &str = "id, name, paired_at, last_push, revoked_at";

fn phone(row: &Row) -> rusqlite::Result<Phone> {
    Ok(Phone {
        id: row.get(0)?,
        name: row.get(1)?,
        paired_at: row.get(2)?,
        last_push: row.get(3)?,
        revoked_at: row.get(4)?,
        readings: 0,
    })
}

/// What `insert` did with a reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stored {
    New,
    /// The desktop heard a measurement a phone had sent; its copy replaced the phone's.
    Claimed,
    Duplicate,
}

const DEVICE_COLUMNS: &str =
    "address, name, fahrenheit, pm_us_aqi, last_seen, last_heard, last_rssi, temp_custom, temp_scale, temp_intercept, temp_checked_at";

fn device(row: &Row) -> rusqlite::Result<Device> {
    let correction = match (row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?) {
        (Some(custom), Some(scale), Some(intercept), Some(checked_at)) => Some(Correction { custom, scale, intercept, checked_at }),
        _ => None,
    };
    Ok(Device {
        address: row.get(0)?,
        name: row.get(1)?,
        fahrenheit: row.get(2)?,
        pm_us_aqi: row.get(3)?,
        last_seen: row.get(4)?,
        last_heard: row.get(5)?,
        last_rssi: row.get(6)?,
        correction,
    })
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens the database for writing, creating and migrating it as needed.
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&conn)?;
        Ok(Store { conn })
    }

    /// Opens an existing database for reading.
    pub fn open_read(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Store { conn })
    }

    /// Stores a reading unless the same measurement is already there (see `Stored`).
    pub fn insert(&self, r: &Reading) -> rusqlite::Result<Stored> {
        insert(&self.conn, r)
    }

    /// Stores many readings in one transaction, calling `on_new` with each
    /// one that was new or claimed; returns (new or claimed, duplicates).
    pub fn insert_all<'a>(
        &mut self,
        readings: impl IntoIterator<Item = &'a Reading>,
        mut on_new: impl FnMut(&Reading),
    ) -> rusqlite::Result<(usize, usize)> {
        let tx = self.conn.transaction()?;
        let (mut new, mut dup) = (0, 0);
        for r in readings {
            if insert(&tx, r)? == Stored::Duplicate {
                dup += 1;
            } else {
                on_new(r);
                new += 1;
            }
        }
        tx.commit()?;
        Ok((new, dup))
    }

    /// Records what the scanner learned about a device. None leaves a field as it was.
    pub fn update_device(&self, d: &Device) -> rusqlite::Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO devices (address, name, fahrenheit, pm_us_aqi, last_heard, last_rssi)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(address) DO UPDATE SET
                    name = coalesce(excluded.name, name),
                    fahrenheit = coalesce(excluded.fahrenheit, fahrenheit),
                    pm_us_aqi = coalesce(excluded.pm_us_aqi, pm_us_aqi),
                    last_heard = coalesce(excluded.last_heard, last_heard),
                    last_rssi = coalesce(excluded.last_rssi, last_rssi)",
            )?
            .execute(params![d.address, d.name, d.fahrenheit, d.pm_us_aqi, d.last_heard, d.last_rssi])?;
        Ok(())
    }

    /// Records a Go's temperature correction as a phone reported it.
    pub fn set_correction(&self, address: &str, c: &Correction) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO devices (address, temp_custom, temp_scale, temp_intercept, temp_checked_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(address) DO UPDATE SET temp_custom = ?2, temp_scale = ?3, temp_intercept = ?4, temp_checked_at = ?5
             WHERE coalesce(temp_checked_at, 0) <= ?5",
            params![address, c.custom, c.scale, c.intercept, c.checked_at],
        )?;
        Ok(())
    }

    /// Rows changed after `after` in the order they changed (inserted, or
    /// claimed by the desktop), with their sequence numbers; for phones to pull.
    pub fn changes(&self, after: i64, limit: i64) -> rusqlite::Result<Vec<(i64, Reading)>> {
        let mut stmt = self.conn.prepare_cached(&format!("SELECT {COLUMNS}, seq FROM readings WHERE seq > ?1 ORDER BY seq LIMIT ?2"))?;
        stmt.query_map(params![after, limit], |row| Ok((row.get(12)?, reading(row)?)))?.collect()
    }

    /// How many rows changed after `after`.
    pub fn changes_after(&self, after: i64) -> rusqlite::Result<i64> {
        self.conn.query_row("SELECT COUNT(*) FROM readings WHERE seq > ?1", [after], |r| r.get(0))
    }

    /// Devices, most recently measured first.
    pub fn devices(&self) -> rusqlite::Result<Vec<Device>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {DEVICE_COLUMNS} FROM devices ORDER BY coalesce(last_seen, 0) DESC, address"))?;
        stmt.query_map([], device)?.collect()
    }

    #[cfg(test)]
    pub fn device(&self, address: &str) -> rusqlite::Result<Option<Device>> {
        self.conn
            .query_row(&format!("SELECT {DEVICE_COLUMNS} FROM devices WHERE address = ?1"), [address], device)
            .optional()
    }

    /// The latest reading, of one device or of any.
    pub fn latest(&self, device: Option<&str>, rx: Receiver) -> rusqlite::Result<Option<Reading>> {
        let rx = rx.sql();
        self.conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM readings WHERE (?1 IS NULL OR device = ?1) AND {rx} ORDER BY time DESC LIMIT 1"
                ),
                [device],
                reading,
            )
            .optional()
    }

    /// Readings in [from, to), oldest first, at most `limit` (the newest ones
    /// if there are more).
    pub fn readings(
        &self,
        device: Option<&str>,
        rx: Receiver,
        from: i64,
        to: i64,
        limit: i64,
    ) -> rusqlite::Result<Vec<Reading>> {
        let rx = rx.sql();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT * FROM (
                SELECT {COLUMNS} FROM readings
                WHERE time >= ?1 AND time < ?2 AND (?3 IS NULL OR device = ?3) AND {rx}
                ORDER BY time DESC LIMIT ?4
             ) ORDER BY time"
        ))?;
        stmt.query_map(params![from, to, device, limit], reading)?.collect()
    }

    /// Calls `f` with every reading in [from, to), oldest first.
    pub fn for_each(
        &self,
        device: Option<&str>,
        rx: Receiver,
        from: i64,
        to: i64,
        mut f: impl FnMut(Reading) -> bool,
    ) -> rusqlite::Result<()> {
        let rx = rx.sql();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM readings
             WHERE time >= ?1 AND time < ?2 AND (?3 IS NULL OR device = ?3) AND {rx} ORDER BY time"
        ))?;
        let mut rows = stmt.query(params![from, to, device])?;
        while let Some(row) = rows.next()? {
            if !f(reading(row)?) {
                break;
            }
        }
        Ok(())
    }

    /// Average, minimum and maximum of `metric` per bucket, skipping empty
    /// buckets, with how many readings each receiver contributed. Go Live's
    /// `ReadingStore.series` query, grouped by receiver too and merged here.
    pub fn series(&self, metric: Metric, device: Option<&str>, rx: Receiver, w: &Window) -> rusqlite::Result<Vec<Bucket>> {
        // The column name comes from Metric, never from the request.
        let c = metric.key();
        let rx = rx.sql();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT ((time + ?1) / ?2) * ?2 - ?1 AS b, phone_id, AVG({c}), MIN({c}), MAX({c}), COUNT({c})
             FROM readings
             WHERE time >= ?3 AND time < ?4 AND {c} IS NOT NULL AND (?5 IS NULL OR device = ?5) AND {rx}
             GROUP BY b, phone_id ORDER BY b, phone_id"
        ))?;
        let mut out: Vec<Bucket> = Vec::new();
        let rows = stmt.query_map(params![w.offset, w.bucket, w.from, w.to, device], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
        })?;
        for row in rows {
            let (start, phone, avg, min, max, count): (i64, Option<i64>, f64, f64, f64, i64) = row?;
            match out.last_mut() {
                Some(b) if b.start == start => {
                    let total = b.count + count;
                    b.avg = (b.avg * b.count as f64 + avg * count as f64) / total as f64;
                    b.min = b.min.min(min);
                    b.max = b.max.max(max);
                    b.count = total;
                    b.receivers.push((phone, count));
                }
                _ => out.push(Bucket { start, avg, min, max, count, receivers: vec![(phone, count)] }),
            }
        }
        Ok(out)
    }

    /// (time, value, phone id) of `metric` in [from, to), oldest first.
    pub fn values(
        &self,
        metric: Metric,
        device: Option<&str>,
        rx: Receiver,
        from: i64,
        to: i64,
    ) -> rusqlite::Result<Vec<(i64, f64, Option<i64>)>> {
        let c = metric.key();
        let rx = rx.sql();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT time, {c}, phone_id FROM readings
             WHERE time >= ?1 AND time < ?2 AND {c} IS NOT NULL AND (?3 IS NULL OR device = ?3) AND {rx} ORDER BY time"
        ))?;
        stmt.query_map(params![from, to, device], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect()
    }

    // ---- phones ----

    /// Pairs a new phone; returns its id.
    pub fn add_phone(&self, name: &str, token_hash: &str, now: i64) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO phones (name, token_hash, paired_at) VALUES (?1, ?2, ?3)",
            params![name, token_hash, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Gives a phone a new token (pairing it again), undoing any removal.
    /// False when there's no such phone.
    pub fn repair_phone(&self, id: i64, token_hash: &str, now: i64) -> rusqlite::Result<bool> {
        Ok(self.conn.execute(
            "UPDATE phones SET token_hash = ?2, paired_at = ?3, revoked_at = NULL WHERE id = ?1",
            params![id, token_hash, now],
        )? == 1)
    }

    pub fn rename_phone(&self, id: i64, name: &str) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("UPDATE phones SET name = ?2 WHERE id = ?1", params![id, name])? == 1)
    }

    /// Removes a phone: its token stops working, its readings stay.
    pub fn revoke_phone(&self, id: i64, now: i64) -> rusqlite::Result<bool> {
        Ok(self.conn.execute(
            "UPDATE phones SET token_hash = NULL, revoked_at = coalesce(revoked_at, ?2) WHERE id = ?1",
            params![id, now],
        )? == 1)
    }

    /// The phone a token belongs to, unless it was removed.
    pub fn phone_by_token(&self, token_hash: &str) -> rusqlite::Result<Option<Phone>> {
        self.conn
            .query_row(&format!("SELECT {PHONE_COLUMNS} FROM phones WHERE token_hash = ?1"), [token_hash], phone)
            .optional()
    }

    pub fn phone(&self, id: i64) -> rusqlite::Result<Option<Phone>> {
        self.conn.query_row(&format!("SELECT {PHONE_COLUMNS} FROM phones WHERE id = ?1"), [id], phone).optional()
    }

    pub fn touch_phone(&self, id: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE phones SET last_push = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// Every phone, in pairing order, with how many readings each has.
    pub fn phones(&self) -> rusqlite::Result<Vec<Phone>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PHONE_COLUMNS}, (SELECT COUNT(*) FROM readings WHERE phone_id = phones.id) FROM phones ORDER BY id"
        ))?;
        stmt.query_map([], |row| Ok(Phone { readings: row.get(5)?, ..phone(row)? }))?.collect()
    }

    /// Earliest stored reading time, epoch ms.
    pub fn first_time(&self) -> rusqlite::Result<Option<i64>> {
        self.conn.query_row("SELECT MIN(time) FROM readings", [], |r| r.get(0))
    }

    pub fn count(&self) -> rusqlite::Result<i64> {
        self.conn.query_row("SELECT COUNT(*) FROM readings", [], |r| r.get(0))
    }

    /// Writes a consistent copy of the database to `to`.
    pub fn backup_to(&self, to: &Path) -> rusqlite::Result<()> {
        self.conn.execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
        Ok(())
    }
}

fn insert(conn: &Connection, r: &Reading) -> rusqlite::Result<Stored> {
    let inserted = conn
        .prepare_cached(
            "INSERT INTO readings (time, device, packet_id, pm25, co2, temperature, humidity, pm1, pm10, battery, rssi, phone_id, seq)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, (SELECT coalesce(MAX(seq), 0) + 1 FROM readings)
             WHERE NOT EXISTS (
                SELECT 1 FROM readings WHERE device = ?2 AND time BETWEEN ?1 - ?13 AND ?1 + ?13 AND packet_id = ?3
             )",
        )?
        .execute(params![
            r.time,
            r.device,
            r.packet_id,
            r.pm25,
            r.co2,
            r.temperature,
            r.humidity,
            r.pm1,
            r.pm10,
            r.battery,
            r.rssi,
            r.phone_id,
            DUPLICATE_WINDOW_MS,
        ])?
        == 1;
    if !inserted {
        // The desktop's copy wins over a phone's: take over its row.
        if r.phone_id.is_none() {
            let claimed = conn
                .prepare_cached(
                    "UPDATE readings SET phone_id = NULL, time = ?1, rssi = ?4, seq = (SELECT MAX(seq) + 1 FROM readings)
                     WHERE device = ?2 AND packet_id = ?3 AND time BETWEEN ?1 - ?5 AND ?1 + ?5 AND phone_id IS NOT NULL",
                )?
                .execute(params![r.time, r.device, r.packet_id, r.rssi, DUPLICATE_WINDOW_MS])?;
            if claimed > 0 {
                return Ok(Stored::Claimed);
            }
        }
        return Ok(Stored::Duplicate);
    }
    {
        conn.prepare_cached(
            "INSERT INTO devices (address, last_seen) VALUES (?1, ?2)
             ON CONFLICT(address) DO UPDATE SET last_seen = max(coalesce(last_seen, 0), excluded.last_seen)",
        )?
        .execute(params![r.device, r.time])?;
    }
    Ok(Stored::New)
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > VERSION {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {version} is newer than this build ({VERSION})"
        )));
    }
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE readings (
                time INTEGER NOT NULL,
                device TEXT NOT NULL,
                packet_id INTEGER NOT NULL,
                pm25 REAL, co2 REAL, temperature REAL, humidity REAL,
                pm1 REAL, pm10 REAL, battery REAL,
                rssi INTEGER,
                source TEXT NOT NULL
             );
             CREATE INDEX readings_time ON readings(time);
             CREATE INDEX readings_device_time ON readings(device, time);
             CREATE TABLE devices (
                address TEXT PRIMARY KEY,
                name TEXT,
                fahrenheit INTEGER,
                pm_us_aqi INTEGER,
                last_seen INTEGER,
                last_heard INTEGER,
                last_rssi INTEGER
             );
             PRAGMA user_version = 1;
             COMMIT;",
        )?;
    }
    if version < 2 {
        // Paired phones, and each reading's receiver in place of a source
        // label. Every earlier row (ble, import, phone) was this machine's:
        // no phone had pushed, and the one import was Go Live desktop's file.
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE phones (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                token_hash TEXT UNIQUE,
                paired_at INTEGER NOT NULL,
                last_push INTEGER,
                revoked_at INTEGER
             );
             ALTER TABLE readings ADD COLUMN phone_id INTEGER REFERENCES phones(id);
             ALTER TABLE readings DROP COLUMN source;
             PRAGMA user_version = 2;
             COMMIT;",
        )?;
    }
    if version < 3 {
        // A change sequence for phones to pull from (bumped on insert and on
        // a desktop claim), and each Go's temperature correction for display.
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE readings ADD COLUMN seq INTEGER;
             UPDATE readings SET seq = rowid;
             CREATE INDEX readings_seq ON readings(seq);
             ALTER TABLE devices ADD COLUMN temp_custom INTEGER;
             ALTER TABLE devices ADD COLUMN temp_scale REAL;
             ALTER TABLE devices ADD COLUMN temp_intercept REAL;
             ALTER TABLE devices ADD COLUMN temp_checked_at INTEGER;
             PRAGMA user_version = 3;
             COMMIT;",
        )?;
    }
    Ok(())
}

/// The database: a shared writer, and a fresh reader per request.
#[derive(Clone)]
pub struct Db {
    path: PathBuf,
    writer: Arc<Mutex<Store>>,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        Ok(Db { path: path.to_owned(), writer: Arc::new(Mutex::new(Store::open(path)?)) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self) -> MutexGuard<'_, Store> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn read(&self) -> rusqlite::Result<Store> {
        Store::open_read(&self.path)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A database in a fresh temporary directory, removed when dropped.
    pub struct TempDb {
        pub db: Db,
        dir: PathBuf,
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub fn temp_db() -> TempDb {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir()
            .join(format!("golive-server-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        TempDb { db: Db::open(&dir.join("golive.db")).unwrap(), dir }
    }

    pub fn reading(time: i64, packet_id: i64, co2: f64) -> Reading {
        Reading {
            time,
            device: "10:BD:A3:E5:10:1A".into(),
            packet_id,
            co2: Some(co2),
            ..Default::default()
        }
    }

    fn from_phone(mut r: Reading, id: i64) -> Reading {
        r.phone_id = Some(id);
        r
    }

    #[test]
    fn drops_the_same_measurement_from_another_receiver() {
        let t = temp_db();
        let store = t.db.write();
        assert_eq!(store.insert(&reading(1_000_000, 7, 600.0)).unwrap(), Stored::New);
        // A phone heard the same packet 4 s later.
        assert_eq!(store.insert(&from_phone(reading(1_004_000, 7, 600.0), 1)).unwrap(), Stored::Duplicate);
        // The next measurement, and the same id after it wrapped hours later.
        assert_eq!(store.insert(&reading(1_060_000, 8, 610.0)).unwrap(), Stored::New);
        assert_eq!(store.insert(&reading(1_000_000 + 4 * 3_600_000, 7, 620.0)).unwrap(), Stored::New);
        // The same id from another Go.
        let mut other = reading(1_000_000, 7, 600.0);
        other.device = "AA:BB:CC:DD:EE:FF".into();
        assert_eq!(store.insert(&other).unwrap(), Stored::New);
        assert_eq!(store.count().unwrap(), 4);
        assert_eq!(store.latest(None, Receiver::Phones).unwrap(), None);
    }

    #[test]
    fn the_desktop_claims_what_a_phone_sent_first() {
        let t = temp_db();
        let store = t.db.write();
        let id = store.add_phone("Pixel", "hash", 0).unwrap();
        assert_eq!(store.insert(&from_phone(reading(1_000_000, 7, 600.0), id)).unwrap(), Stored::New);
        // A second phone's copy is a duplicate; the first phone keeps it.
        assert_eq!(store.insert(&from_phone(reading(1_001_000, 7, 600.0), id + 1)).unwrap(), Stored::Duplicate);
        let mut desktop = reading(1_003_000, 7, 600.0);
        desktop.rssi = Some(-50);
        assert_eq!(store.insert(&desktop).unwrap(), Stored::Claimed);
        // Claimed once: hearing it again is a duplicate.
        assert_eq!(store.insert(&desktop).unwrap(), Stored::Duplicate);
        let r = store.latest(None, Receiver::All).unwrap().unwrap();
        assert_eq!((r.phone_id, r.time, r.rssi), (None, 1_003_000, Some(-50)));
        assert_eq!(store.count().unwrap(), 1);
    }

    #[test]
    fn changes_follow_inserts_and_claims() {
        let t = temp_db();
        let store = t.db.write();
        let id = store.add_phone("Pixel", "h", 0).unwrap();
        store.insert(&from_phone(reading(1_000_000, 7, 600.0), id)).unwrap();
        store.insert(&reading(2_000_000, 8, 610.0)).unwrap();
        let c = store.changes(0, 10).unwrap();
        assert_eq!(c.iter().map(|(s, r)| (*s, r.packet_id)).collect::<Vec<_>>(), vec![(1, 7), (2, 8)]);
        // The desktop claims the phone's row: it moves to the end of the feed.
        store.insert(&reading(1_001_000, 7, 600.0)).unwrap();
        let c = store.changes(2, 10).unwrap();
        assert_eq!((c[0].0, c[0].1.packet_id, c[0].1.phone_id), (3, 7, None));
        assert_eq!(store.changes_after(0).unwrap(), 2);
    }

    #[test]
    fn keeps_the_newest_correction() {
        let t = temp_db();
        let s = t.db.write();
        let c = |at, intercept| Correction { custom: true, scale: 1.0, intercept, checked_at: at };
        s.set_correction("A", &c(10, -1.5)).unwrap();
        s.set_correction("A", &c(5, -3.0)).unwrap();
        assert_eq!(s.device("A").unwrap().unwrap().correction, Some(c(10, -1.5)));
    }

    #[test]
    fn phones_pair_rename_and_revoke() {
        let t = temp_db();
        let store = t.db.write();
        let id = store.add_phone("Pixel", "h1", 10).unwrap();
        assert_eq!(store.phone_by_token("h1").unwrap().unwrap().name, "Pixel");
        store.insert(&from_phone(reading(1_000, 1, 600.0), id)).unwrap();
        assert!(store.rename_phone(id, "Pixel 8").unwrap());
        assert!(store.revoke_phone(id, 20).unwrap());
        assert_eq!(store.phone_by_token("h1").unwrap(), None);
        let p = &store.phones().unwrap()[0];
        assert_eq!((p.name.as_str(), p.revoked_at, p.readings), ("Pixel 8", Some(20), 1));
        // Pairing again: a new token, the same id.
        assert!(store.repair_phone(id, "h2", 30).unwrap());
        assert_eq!(store.phone_by_token("h2").unwrap().unwrap().revoked_at, None);
        assert!(!store.rename_phone(id + 5, "nobody").unwrap());
    }

    #[test]
    fn filters_and_counts_by_receiver() {
        let t = temp_db();
        let mut s = t.db.write();
        let id = s.add_phone("Pixel", "h", 0).unwrap();
        s.insert_all(
            &[reading(0, 1, 600.0), from_phone(reading(10_000, 2, 700.0), id), from_phone(reading(70_000, 3, 650.0), id)],
            |_| {},
        )
        .unwrap();
        drop(s);
        let r = t.db.read().unwrap();
        let w = Window { from: 0, to: 120_000, bucket: 60_000, offset: 0 };
        let b = r.series(Metric::Co2, None, Receiver::All, &w).unwrap();
        assert_eq!((b[0].count, b[0].avg, b[0].min, b[0].max), (2, 650.0, 600.0, 700.0));
        assert_eq!(b[0].receivers, vec![(None, 1), (Some(id), 1)]);
        assert_eq!(b[1].receivers, vec![(Some(id), 1)]);
        assert_eq!(r.series(Metric::Co2, None, Receiver::Desktop, &w).unwrap().len(), 1);
        assert_eq!(r.readings(None, Receiver::Phone(id), 0, i64::MAX, 10).unwrap().len(), 2);
        assert_eq!(r.readings(None, Receiver::Phone(id + 1), 0, i64::MAX, 10).unwrap().len(), 0);
        assert_eq!(r.values(Metric::Co2, None, Receiver::Phones, 0, i64::MAX).unwrap()[0], (10_000, 700.0, Some(id)));
        assert_eq!(Receiver::parse("7"), Some(Receiver::Phone(7)));
        assert_eq!(Receiver::parse("nope"), None);
    }

    #[test]
    fn migrates_version_1_rows_to_the_desktop() {
        let t = temp_db();
        let path = t.db.path().with_file_name("v1.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE readings (time INTEGER NOT NULL, device TEXT NOT NULL, packet_id INTEGER NOT NULL,
                pm25 REAL, co2 REAL, temperature REAL, humidity REAL, pm1 REAL, pm10 REAL, battery REAL,
                rssi INTEGER, source TEXT NOT NULL);
             CREATE INDEX readings_time ON readings(time);
             CREATE INDEX readings_device_time ON readings(device, time);
             CREATE TABLE devices (address TEXT PRIMARY KEY, name TEXT, fahrenheit INTEGER, pm_us_aqi INTEGER,
                last_seen INTEGER, last_heard INTEGER, last_rssi INTEGER);
             INSERT INTO readings (time, device, packet_id, co2, source) VALUES (1, 'A', 1, 600, 'ble'), (2, 'A', 2, 610, 'import');
             PRAGMA user_version = 1;",
        )
        .unwrap();
        drop(conn);
        let s = Store::open(&path).unwrap();
        assert_eq!(s.readings(None, Receiver::Desktop, 0, 10, 10).unwrap().len(), 2);
        assert_eq!(s.phones().unwrap(), vec![]);
    }

    #[test]
    fn insert_all_counts_duplicates_and_tracks_devices() {
        let t = temp_db();
        let rows = [reading(1_000, 1, 600.0), reading(61_000, 2, 610.0), reading(2_000, 1, 600.0)];
        let (new, dup) = t.db.write().insert_all(&rows, |_| {}).unwrap();
        assert_eq!((new, dup), (2, 1));
        let r = t.db.read().unwrap();
        assert_eq!(r.devices().unwrap()[0].last_seen, Some(61_000));
        assert_eq!(r.latest(None, Receiver::All).unwrap().unwrap().co2, Some(610.0));
        assert_eq!(r.readings(None, Receiver::All, 0, i64::MAX, 1).unwrap().len(), 1);
    }

    #[test]
    fn device_updates_keep_what_they_dont_mention() {
        let t = temp_db();
        let s = t.db.write();
        let address = "10:BD:A3:E5:10:1A".to_string();
        s.update_device(&Device { address: address.clone(), name: Some("Go".into()), fahrenheit: Some(true), ..Default::default() })
            .unwrap();
        s.update_device(&Device { address: address.clone(), last_rssi: Some(-60), last_heard: Some(5), ..Default::default() })
            .unwrap();
        let d = s.device(&address).unwrap().unwrap();
        assert_eq!(d.name.as_deref(), Some("Go"));
        assert_eq!(d.fahrenheit, Some(true));
        assert_eq!(d.last_rssi, Some(-60));
    }

    #[test]
    fn series_buckets_and_skips_nulls() {
        let t = temp_db();
        {
            let mut s = t.db.write();
            let mut no_co2 = reading(30_000, 2, 0.0);
            no_co2.co2 = None;
            s.insert_all(&[reading(0, 1, 600.0), no_co2, reading(50_000, 3, 700.0), reading(70_000, 4, 650.0)], |_| {}).unwrap();
        }
        let w = Window { from: 0, to: 120_000, bucket: 60_000, offset: 0 };
        let b = t.db.read().unwrap().series(Metric::Co2, None, Receiver::All, &w).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].start, b[0].avg, b[0].min, b[0].max, b[0].count), (0, 650.0, 600.0, 700.0, 2));
        assert_eq!((b[1].start, b[1].count), (60_000, 1));
    }

    #[test]
    fn reopening_keeps_the_schema() {
        let t = temp_db();
        t.db.write().insert(&reading(0, 1, 600.0)).unwrap();
        let again = Store::open(t.db.path()).unwrap();
        assert_eq!(again.count().unwrap(), 1);
    }
}
