# Common code: what's duplicated, and what to do about it

There are three languages: Rust (`server/src`), Kotlin (`android/…/golive`)
and JavaScript (`server/web/app.js`). Each receiver has to work on its own,
so most of this logic will keep living in more than one place. The aim is
to make drift **fail a build**, and to have one copy wherever a single
copy can serve everyone.

## Inventory

| Logic | Rust | Kotlin | JS | In step today? |
|---|---|---|---|---|
| BTHome v2 decoder, units scan response | `bthome.rs` | `Bthome.kt`, `Units.kt` | – | ✅ The firmware vectors are copied into both test files |
| Metrics: keys, labels, decimals, °F, base units | `metric.rs` | `Reading.kt` | from `/api/meta` | ✅ |
| Health bands | `metric.rs` | `Reading.kt` (adds range labels such as "9.1–35.4") | from `/api/meta` | ✅ Values match. Range labels exist only in Kotlin |
| PM2.5 → US AQI | `aqi_from_pm25` | `Aqi.fromPm25` | `aqiFromPm25` | ✅ The same 6 segments, written out three times |
| Repeat filter (30 min) | `ReadingFilter` | `ReadingFilter.kt` | – | ✅ |
| Trend ranges, nice bucket sizes, bucket alignment | `trend.rs` | `TrendRange.kt`, `Smoothing.kt` (`Resampling`) | – | ✅ |
| **Line gaps** | – | `gapMs = max(2.5 × bucket, 10 min)` | `max(2 × bucket, 10 min)` | ❌ **Drift.** The same data breaks into lines in different places |
| Dedup: the same Go and packet id within ±2 min, desktop wins | `db.rs` `insert` (SQL) | `ReadingStore.decide` and `store` | – | ✅ Each side has its own tests |
| Daily summary (weighting up to 10 min, band time, receiver time) | `daily.rs` | `Daily` in `ServerData.kt` | – | ✅ The Kotlin test copies the Rust test case by hand |
| CSV header and columns | `csv.rs` | `Csv.kt` | – | ✅ Identical header string |
| Pairing link and token format | `pairing.rs` | `Sync.parsePairLink` | – | ✅ |
| Sync wire format: `/api/readings` in, `/api/changes`, `/api/series`, `/api/daily`, `/api/latest` out | `api.rs` (serde) | `Sync.encode`, `ServerData` parsers | the web uses its own | ⚠️ Only hand-written JSON in the Kotlin tests checks it |
| Receiver palette (desktop = slot 1, phones by id, grey for Mixed) | – | `Theme.kt` | `style.css` `--rx-*` | ✅ Copied by hand |
| Level colours | `Level::rgb` (served) | `Theme.kt` | from `/api/meta` | ⚠️ Not checked |

## Recommendations, in order

### 1. `shared/vectors/`: one set of test cases that both suites run (do this first)

This is plain JSON. `cargo test` reads it with
`include_str!("../../shared/vectors/…")`, and the app's unit tests read it as
a test resource: `sourceSets["test"].resources.srcDir("../../shared/vectors")`.
Neither build depends on the other's toolchain.

| File | Cases |
|---|---|
| `bthome.json` | Packet hex → decoded fields, or null (from the firmware), plus units scan responses |
| `metrics.json` | Value → band per metric (including the edges), PM2.5 → AQI, °C → °F, formatting |
| `buckets.json` | Span → bucket, window → aligned start in a fixed offset, and the **gap threshold** per bucket (this fixes the drift above) |
| `dedup.json` | Existing rows plus an incoming row → Inserted, Duplicate or Claimed |
| `daily.json` | (time, value, receiver) rows → per-day band ms, receiver ms, avg, min, max |
| `csv.json` | Readings ↔ CSV lines, both ways |
| `pairing.json` | Links → parsed or refused |
| `api/*.json` | A sample response for each endpoint the phone reads. The server tests check that their output has the same shape (same keys and types); the app parses the same files |

Cost: about a day. Payoff: every row in the table above is covered, and the
copy-pasted vectors in `BthomeTest` and `bthome.rs` go away.

### 2. One table for the constants

Some things are data, not logic: bands with their range labels, AQI segments,
the dedup window, the repeat gap, trend ranges, nice buckets, the gap rule,
level colours and the receiver palette. Put them in
`shared/spec.json` once. Then:

- **Rust:** `build.rs` generates `spec.rs` constants, which keeps them `const`.
- **Kotlin:** a small Gradle task generates `Spec.kt` into `build/generated`.
- **Web:** `/api/meta` already serves the bands. Add the AQI segments and
  palette to it, delete `AQI_SEGMENTS` from `app.js`, and serve the
  `--rx-*` and level colours from the same table.

This removes the hand copies. Vectors (1) still guard the *logic* that uses
them. Cost: a day or two. Do it after (1), so the vectors prove nothing changed.

### 3. Fewer paths in the app

Now that the phone pulls everything, its charts read the local store.
`MainViewModel` still asks the server for `/api/series` and `/api/daily`
before the first pull finishes. That cold-start path, and the
`ServerData.series`, `ServerData.daily` and `ServerData.latest` parsers
behind it, could go. In their place, show "Downloading history… n of m"
until the first pull finishes. That removes about 150 lines and one copy of
the API contract.
`Smoothing.kt` now holds only `runs` and `gapMs`, so rename it.

### 4. A Rust core for Android (not now)

The pure Kotlin logic could be a Rust crate (`core/`) called from Android
through UniFFI: the decoder, metrics, dedup decision, daily summary, CSV and
pairing. That's about 700 lines today. It would give one implementation, but
costs a lot:

- the NDK and cargo-ndk in the Gradle build;
- `.so` files for 3–4 ABIs (about 1–2 MB);
- JNI marshalling on the scan path.

With (1) and (2) in place, the duplicated logic is small and fully checked.
Reconsider only if the phone takes on much more server-like logic.

### Keep separate

- The BLE stacks (BlueZ D-Bus vs Android scanner) and GATT configuration,
  which only the phone does.
- The storage schemas. Both use SQLite, but they have different
  migrations and cursors (server `seq`, phone `rowid`). The shared
  dedup and bucket vectors cover their behaviour, not their SQL.
- The UIs: Compose and the web. They share data and colours (2), not code.
