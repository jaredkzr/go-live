# CLAUDE.md

See [README.md](README.md) for what the server does, its API and how to run it.

- Rust 2024, one binary: axum + tokio for HTTP, rusqlite (bundled), zbus
  (blocking) for BlueZ. The scanner and the recorder run on their own
  threads; database work in handlers goes through `spawn_blocking`.
- `bthome.rs` and `metric.rs` mirror the Android app (`../android/app/src/main/java/sh/kizer/golive`:
  `Bthome.kt`, `Reading.kt`, `Units.kt`) and the firmware's `go_bthome.cpp`.
  Keep them in step, test vectors included. `web/app.js` mirrors
  `aqi_from_pm25`. They came from Go Live desktop, which was deleted on
  2026-11-29; these copies are now the Linux reference.
- The top bar (`tray.rs`, `topbar.rs`) is a client: it reads `/api/latest`
  over HTTP and never touches BlueZ or the database.
- Every reading has a receiver: `phone_id` NULL is this machine's scanner.
  `db::insert` keeps one row per measurement, and the desktop's copy wins
  (`Stored::Claimed`). Auth is in `api.rs`'s `who`: tailnet admin counts only
  from a loopback peer, which needs `into_make_service_with_connect_info`.
  Tests set the peer with a `ConnectInfo` extension.
- Bump `db.rs`'s `VERSION` with a migration step for any schema change: the
  database holds years of readings.
- `web/` is compiled in with `include_bytes!`: rebuild after editing it.
- `cargo test` covers the decoder, dedup, buckets, daily bands, CSV and the API
  (token, import/export round trip).
- To try the dashboard against a copy, run it with
  `--config <file>`, pointing at a scratch `db` and another port.
