# Common code between the server, the web and the app

There are three languages: Rust (`server/src`), Kotlin (`android/…/golive`)
and JavaScript (`server/web/app.js`). Each receiver has to work alone, so
the logic still lives in two places. Since 2026-11-30, though:

- **Constants exist once**, in `shared/spec.json`. The build generates the
  copies.
- **Behaviour is pinned by shared cases** in `shared/vectors/`, which both
  test suites run. A change on one side fails the other side's build until
  both agree.

## `shared/spec.json`: one copy of the constants

| What | Rust | Kotlin | Web |
|---|---|---|---|
| Levels and their colours | `spec::LEVEL_*` → `Level` | `Spec.LEVEL_*` → `Level.color()` | `/api/meta` band colours, `--level-*` |
| Metrics: label, unit, decimals, bands (with range and AQI text), guidance | `spec::METRICS` → `Metric` | `Spec.METRICS` → `Metric` | `/api/meta` |
| PM2.5 → US AQI segments | `aqi_from_pm25` | `Aqi.fromPm25` | `/api/meta` `aqi_pm25` |
| Repeat gap, duplicate window, daily weight cap | `metric.rs`, `db.rs`, `daily.rs` | `ReadingFilter`, `ReadingStore`, `Daily` | – |
| Trend ranges, nice buckets, target points, **gap rule** | `trend.rs` | `TrendRange`, `Resampling`, `Gaps` | `/api/meta` `ranges`, `gap` |
| CSV header, pairing link, token format, name limit | `csv.rs`, `pairing.rs` | `Csv`, `Sync` | – |
| Receiver palette, Mixed, sequential ramp | – | `Theme.kt` | `/spec.css` (`--rx-*`, `--seq-*`) |

How each side reads it:

- **Rust:** `server/build.rs` writes `spec.rs` and `spec.css` into OUT_DIR.
- **Kotlin:** the `generateSpec` Gradle task writes `Spec.kt` into
  `build/generated/spec`.
- **Both:** a test checks that the hand-written enums (`Level`, `Metric`,
  `TrendRange`) are in the spec's order.

## `shared/vectors/`: one set of cases

| File | Server test | App test (`VectorsTest`) |
|---|---|---|
| `bthome.json`: packets and scan responses (from the firmware's vectors) | `vectors::bthome` | `bthome` |
| `metrics.json`: bands, AQI, formatting | `vectors::metrics` | `metrics` |
| `buckets.json`: bucket sizes, starts, windows, gap rule, runs | `vectors::buckets` | `buckets` |
| `filter.json`: repeat filter | `vectors::filter` | `filter` |
| `dedup.json`: new, duplicate or claimed, and the rows afterwards | `vectors::dedup` (real SQLite) | `dedup` (`sameMeasurement` plus `decide`; the store runs the same match in SQL) |
| `daily.json`: per-day band, receiver and measured time | `vectors::daily` | `daily` |
| `csv.json`: export lines | `vectors::csv` (and parses them back) | `csv` |
| `pairing.json`: links made and refused, names | `vectors::pairing` | `pairing` |
| `api/push.json`: a phone's batch and the server's exact answer | `api::shared_push_vectors` | `push` (`Sync.encode`, `Sync.outcome`) |
| `api/changes.json`: a page of `/api/changes`, exactly | `api::shared_changes_vectors` | `changes` (`ServerData.changes`) |

The web has no test runner, so its logic has no tests of its own. It takes
the constants it shares from `/api/meta` and `/spec.css`.

## What the shared cases caught

- **Rounding.** The server rounded halves to even on the binary value
  (23.45 showed as 23.4), while the app rounded up (23.5). Now all three
  round halves away from zero: the server and the app on the decimal value,
  the web (in `fmt`) on the scaled value.
- **CSV in UTC.** The app wrote `Z` and the server `+00:00`. Both now write
  `+00:00`.
- **The line-gap rule.** The web used 2 × bucket and the app 2.5 × bucket
  (both with a 10-minute floor). Bucket starts are aligned, so the two
  never actually broke lines differently. There is now one rule in the
  spec: 2 buckets, 10 minutes.

## The app reads only its own store

Before its first pull finished, the app used to ask the server for
`/api/series` and `/api/daily`. That path is gone, along with the
`ServerData.series`, `daily` and `latest` parsers and `ServerSync.get`.
Until the first pull finishes, charts show what the store holds so far,
with a note: "Downloading history from golive-server: n of m readings".
`Smoothing.kt` is now `Resampling.kt` (`Resampling`, `Gaps`), and the
day summaries are in `Daily.kt`.

## Not shared, on purpose

- **A Rust core for Android (UniFFI).** It would mean the NDK, native
  libraries for 3–4 ABIs and JNI on the scan path, all for about 700 lines
  that the vectors now hold to the same results. Reconsider only if the
  phone takes on much more server-like logic.
- **The BLE stacks, storage schemas and UIs.** They differ by platform. The
  vectors cover their behaviour, not their code.

## Adding to it

- **A new constant:** add it to `spec.json`, then to `build.rs` and the
  `GenerateSpec` task in `android/app/build.gradle.kts`.
- **A behaviour change:** edit the vectors first, then make both test
  suites pass.
