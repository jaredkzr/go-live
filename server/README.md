# golive-server

Records an AirGradient Go's readings from its BTHome v2 broadcast (custom
firmware, [jaredkzr/firmware-core](https://github.com/jaredkzr/firmware-core))
in SQLite, and serves a dashboard and API on the LAN and the tailnet. Like Go
Live on the phone and desktop, it only listens and never connects, so the Go
keeps sleeping between measurements in Portable Sleep.

- **LAN:** `http://<lan-ip>:8787`
- **Tailnet:** `https://<host>.<tailnet>.ts.net` (`tailscale serve`), or
  `http://<tailscale-ip>:8787`

## What it does

- **Listens** through BlueZ over D-Bus (`ble.rs`) and decodes the broadcast
  (`bthome.rs`). `bthome.rs` and `metric.rs` (bands, colours, US AQI,
  `ReadingFilter`) mirror the Android app's; keep them in step.
- **Stores** one row per measurement in `~/.local/share/golive-server/golive.db`,
  in °C and µg/m³. Rows that share a device and packet id within ±2 min are the
  same measurement, so the server, phone pushes and re-imports never double up.
  The Go's Bluetooth address is a public one, fixed in its chip, so every
  receiver sees the same one. Schema changes go through `PRAGMA user_version`
  migrations in `db.rs`.
- **Knows who heard each reading:** this desktop's scanner, or a paired phone
  (`phone_id`). When both heard a measurement, the desktop's copy wins: it
  takes over a row a phone sent first. Between phones, the first to arrive
  keeps it. So a phone's rows are times only that phone heard the Go: away
  from the desktop.
- **Backs up** with a `VACUUM INTO` snapshot a day in `backups/` next to the
  database, keeping 7.
- **Serves** a dashboard embedded in the binary (`web/`, with uPlot vendored):
  - Live: tiles that update over SSE.
  - Trends: 1 h to 1 y, with the average, min–max range and health bands.
  - Daily: a calendar coloured by each day's band, plus time in each band.
  - Data: paired phones, CSV import and export, and the API reference.
  - Everywhere: a Heard by filter (everyone, the desktop, any phone, one
    phone). Charts get a strip above them, coloured by who heard each bucket;
    Live says "Heard here" or "Via Pixel 8 · synced 4 min ago".
- **Sits in the top bar** with `golive-server tray`, which replaces Go Live
  desktop's top bar. It shows the Go's latest readings (the `tray` list in the
  config; PM2.5, CO₂ and temperature by default), read from the server every
  5 s. A click opens an item's menu:
  Open dashboard and Quit top bar. A double
  click opens the dashboard directly (Ubuntu's AppIndicator extension keeps
  single clicks for the menu). The menu also says who heard the latest
  reading. The Go Live launcher (`golive-server open`) opens the dashboard in
  the browser.

## Phones and admin

Each phone running Go Live pairs with its own token, which the server keeps
only as a SHA-256 hash.

- **Pair on the phone:** open the dashboard at the Tailscale address on the
  phone, then Data → Phones → **Pair this phone** → **Open in Go Live**.
- **Pair from the desktop:** **Pair a phone** there shows the same link as a
  QR code, to scan in Go Live or with the phone's camera.

The link is
`golive://pair?v=1&url=<phone_url>&id=<id>&name=<name>&token=glp_…`.

On the Data page:

- **New code** pairs a phone again: the old token stops working.
- **Remove** revokes its token; its readings stay, under its name.

**Admin** (pairing, renaming and removing phones, importing) is either of:

- a request through `tailscale serve` from a login in the config's `admins`.
  Serve connects from loopback and sets `Tailscale-User-Login`, replacing any
  copy the device sent. The header counts only from loopback, so LAN clients
  can't claim it.
- the admin token (`golive-server token`), for the LAN address and scripts.

A phone's token can only push readings. The admin token can't push.

## API

Reads are open; writes need admin or a phone's token (above), as
`Authorization: Bearer <token>`. Times are epoch ms, `YYYY-MM-DD` (local) or
RFC 3339. Reads take `device=` and `receiver=all|desktop|phones|<phone id>`.

| | |
|---|---|
| `GET /api/latest`, `/api/devices`, `/api/status`, `/api/meta` | current state, metric bands |
| `GET /api/readings?from=&to=` | raw readings (default: last hour) |
| `GET /api/series?metric=&range=1h\|4h\|24h\|7d\|30d\|1y` | `[start, avg, min, max, count, [[phone id or null, count], …]]` per bucket (or `from`/`to`/`bucket`) |
| `GET /api/daily?metric=&from=&to=` | per local day: avg, min, max, ms in each band, `receiver_ms` |
| `GET /api/export.csv?from=&to=` | Go Live's CSV export format, plus a `receiver` column |
| `GET /api/live` | SSE: `reading`, `device`, `scanner`, `phone` |
| `GET /api/changes?after=<seq>&limit=` | every row in the order it changed (inserted, or claimed by the desktop), with `phone_id` and `seq` → `{readings, next, remaining, phones}`: what phones pull |
| `POST /api/devices/<address>/correction` | a phone reports the Go's temperature correction `{custom, scale, intercept, checked_at}` (shown on Live) |
| `GET /api/phones` | paired phones (removed ones too), with `last_push` and readings |
| `GET /api/me` | `{admin, tailnet, phone}` for this request |
| `POST /api/readings` | a phone's JSON array of readings (its token) → `{accepted, duplicates, rejected}` |
| `POST /api/import?receiver=desktop\|<id>` | a Go Live CSV export as the body (admin) |
| `POST /api/phones` `{name}` | pair a phone → `{phone, url, qr}` (admin) |
| `POST /api/phones/<id>/pair` | a new token for a phone → `{phone, url, qr}` (admin) |
| `PATCH`, `DELETE /api/phones/<id>` | rename, remove (admin) |

Responses are gzip-compressed for clients that accept it (not the SSE
stream), and request bodies may be sent with `Content-Encoding: gzip`.

Phone push contract: keep a cursor of the last row uploaded, post batches of
the readings recorded since then (`time` in ms, `device`, `packet_id`, metric
fields in °C and µg/m³, `rssi`), and advance the cursor on a 2xx. Duplicates
are harmless; 401 means the phone was removed or re-paired.

## Run

```sh
cargo test && cargo install --path .
golive-server print                 # watch measurements arrive; stores nothing
golive-server import export.csv [PHONE_ID]   # import a CSV, as the desktop's or a phone's
golive-server token                 # the admin token
sudo deploy/install.sh              # systemd unit, ufw, tailscale serve (once)
deploy/install-desktop.sh           # top bar at login, launcher; retires Go Live desktop's
journalctl -u golive-server -f
```

The config, `~/.config/golive-server/config.toml` (`listen`, `db`, `token`,
`backups`, `tray`, `admins`, `phone_url`), is created on first run. The service runs as `jared` and BlueZ's
default D-Bus policy lets it scan. It replaces Go Live desktop, which was
removed on 2026-11-29 after its saved readings were imported.
