# golive-server — plan

A server on **<host>** that listens for the AirGradient Go's BTHome v2
broadcast (custom firmware), stores every measurement in SQLite, accepts
readings pushed by the Go Live Android app, and shows a dashboard on the LAN
and the tailnet.

## Decisions

| | |
|---|---|
| Host | <host> (BlueZ adapter, Tailscale) |
| Stack | One Rust binary: tokio + axum + rusqlite (bundled) + zbus; static frontend embedded in the binary |
| Access | Plain HTTP on `0.0.0.0:8787` (LAN `http://<lan-ip>:8787`) **and** `https://<host>.<tailnet>.ts.net` via `tailscale serve` → `127.0.0.1:8787` |
| Auth | Reads are open. Writes (phone push, CSV import) need `Authorization: Bearer <token>` from the config file |
| Data in | The server's own BLE listener; live pushes from the phone; one-time import of the phone's CSV export |
| Data out | Dashboard (live tiles, trends, daily summaries), CSV export, JSON API |

## Reuse from Go Live

Copied from `sh.kizer.golive-desktop` (since deleted). Their headers say which file they track,
so they can be kept in step with `Bthome.kt` and the firmware's `go_bthome.cpp`:

- `bthome.rs`: decoder and units scan response, with the firmware's test vectors.
- `ble.rs`: the passive BlueZ D-Bus listener; it never connects, so Portable
  Sleep is unaffected. It runs on its own thread and feeds a tokio channel.
  Packets flagged `cached` (from BlueZ's cache, of unknown age) are not stored.
- `metric.rs`: the bands, the colours, `aqi_from_pm25` and `ReadingFilter`
  (drops packet-id repeats within 30 min).

The server exposes the bands and colours at `/api/meta`, so the frontend
doesn't keep its own copy.

The server and the desktop app can run side by side: BlueZ allows several
discovery sessions at once.

## Storage

SQLite in WAL mode at `~/.local/share/golive-server/golive.db`. The Android
app's `ReadingStore` already showed that one table indexed on time aggregates
fast enough at about 525k rows and 30 MB a year, so there are no roll-up tables.

```sql
CREATE TABLE readings (
  time INTEGER NOT NULL,          -- epoch ms (same as Android)
  device TEXT NOT NULL,           -- BLE address
  packet_id INTEGER NOT NULL,
  pm25 REAL, co2 REAL, temperature REAL, humidity REAL,
  pm1 REAL, pm10 REAL, battery REAL,
  rssi INTEGER,
  source TEXT NOT NULL            -- 'ble' | 'phone' | 'import'
);
CREATE INDEX readings_device_time ON readings(device, time);
CREATE INDEX readings_time ON readings(time);

CREATE TABLE devices (
  address TEXT PRIMARY KEY, name TEXT,
  fahrenheit INTEGER, pm_us_aqi INTEGER,   -- the Go's own display units
  last_seen INTEGER, last_rssi INTEGER
);
```

- Values are stored in °C and µg/m³. Conversion to °F and US AQI happens only
  for display.
- **Deduplicating across sources:** the phone and the desktop both hear the
  same measurement, a few seconds apart. A row is skipped when that device
  already has one with the same `packet_id` within ±2 min. One check covers
  BLE, phone pushes and re-imports.
- Schema changes go through `PRAGMA user_version` migrations, as in
  `ReadingStore.VERSION`.
- **Backup:** each night a `VACUUM INTO` snapshot goes to `backups/`, and the
  last 7 are kept.

## HTTP API

| Method | Path | Notes |
|---|---|---|
| GET | `/api/meta` | metrics, units, bands, colours |
| GET | `/api/devices` | the Gos heard, last seen, RSSI, units |
| GET | `/api/latest?device=` | latest reading per device |
| GET | `/api/live` | Server-Sent Events: each new reading as it is stored |
| GET | `/api/series?metric=&range=1h\|4h\|24h\|7d\|30d\|1y` (or `from`/`to`/`bucket`) | avg/min/max/count per bucket, aligned to local time (same SQL as `ReadingStore.series`) |
| GET | `/api/daily?from=&to=&metric=` | per local day: avg, min, max, share of measured time in each band |
| GET | `/api/export.csv?from=&to=` | same format as the phone's `Csv.HEADER`, so it can be re-imported |
| POST | `/api/readings` 🔒 | JSON array of readings from the phone; returns `{accepted, duplicates}` |
| POST | `/api/import` 🔒 | the phone's CSV export as the request body (streamed, in one transaction) |

The contract for the phone push, for the Android change that comes later: the
app keeps a cursor of the last time it uploaded. It posts what it has recorded
since then, in batches, and advances the cursor on a 2xx. Duplicates are
harmless.

## Dashboard

Plain HTML/CSS/JS embedded with `rust-embed`, with uPlot vendored for the
charts. There is no build step and no CDN, so it works without internet.

- **Live:** one tile per metric (PM2.5, PM1.0, PM10, CO₂, temperature,
  humidity, battery) with the band colour and label and a 1 h sparkline.
  Tiles update over SSE. A header shows the device, when it was last heard,
  RSSI, and a warning when the Go has been silent.
- **Trends:** pick a metric and a range from 1 h to 1 y. The chart shows the
  average line, a min–max band, and the health bands shaded behind it.
- **Daily:** a calendar heatmap per metric, coloured by the daily average's
  band. Clicking a day shows that day's chart and stats: average, peak, and
  time in each band.
- **Data:** upload a CSV import (asks for the token once and keeps it in
  localStorage), and download CSV for a date range.
- Units follow the Go's own setting, with a °C/°F and µg/m³/AQI override. The
  page follows the system's light or dark theme and works on a phone.

## Deployment

- `cargo install --path .`, then a **system** systemd unit with `User=jared`,
  so it starts at boot without anyone logging in. That user can already reach
  BlueZ over D-Bus.
- Config in `~/.config/golive-server/config.toml`: `listen`, `db`, `token`.
  The token is generated on first run.
- One-time setup, run with sudo by you:
  - `ufw allow from 192.168.0.0/24 to any port 8787 proto tcp`
  - `tailscale serve --bg --https=443 http://127.0.0.1:8787`
  - The tailnet IP doesn't need a ufw rule if `tailscale0` is already trusted;
    I'll check.

## Tests

- Decoder test vectors carried over, plus `ReadingFilter` and AQI tests.
- Dedup and migration tests against an in-memory database.
- Bucket alignment (local midnight, DST) and daily band shares.
- API tests through axum's `oneshot`: token enforcement, round-tripping a CSV
  import and export.

## Build order

1. Scaffold the crate, copy the decoder and metrics, set up SQLite and
   migrations, write the tests.
2. BLE listener → store, with `--print` to watch it work.
3. Read API and SSE.
4. Dashboard: live → trends → daily → data.
5. Write endpoints with the token, and the CSV import (test it on a real
   phone export).
6. systemd unit, ufw, tailscale serve, nightly backup.
