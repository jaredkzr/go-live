# CLAUDE.md

See [README.md](README.md) for what the server does, its API and how to run it.

- Rust 2024, one binary: axum + tokio for HTTP, rusqlite (bundled), zbus
  (blocking) for BlueZ. The scanner and the recorder run on their own
  threads; database work in handlers goes through `spawn_blocking`.
- Constants shared with the Android app (bands, AQI, buckets, gap rule,
  duplicate window, pairing, colours) live in `../shared/spec.json`.
  `build.rs` generates `spec.rs` (wrapped by `src/spec.rs`) and `/spec.css`,
  and `/api/meta` hands them to `web/app.js`. Edit the JSON, never a copy.
- The logic both receivers implement (decoder, bands and formatting, buckets,
  filter, dedup, daily, CSV, pairing, the push and changes API) is held to
  `../shared/vectors` by `src/vectors.rs` and the `shared_*` API tests. The
  app's `VectorsTest.kt` runs the same files. Change behaviour by changing the
  vectors, then both sides.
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
