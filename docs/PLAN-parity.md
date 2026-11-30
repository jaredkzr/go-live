# Parity and consolidation: desktop and phones as equal peers

Goal: either the desktop or any phone can listen to the Go. They sync with
each other through golive-server, and every one of them can show the same
data and trends.

**Status, 2026-11-29 (decided and built):**
- **Sync:** phones pull everything, gzip-compressed both ways. They push
  every 15 min, plus Sync now.
- **Smoothing:** neither the app nor the web smooths.
- **Temperature correction:** stays in the Go. Phones report it, and the web
  Live view shows it.
- **Built:**
  - server schema v3 (`seq`, device correction), `/api/changes`, gzip;
  - phone store v4 (`receiver`, dedup with the desktop winning), pull in
    `ServerSync`, local-first charts.
- **Shared code, 2026-11-30:** `shared/spec.json` and `shared/vectors/`
  (see `common-code.md`). The app's charts now read only its store.
- **Still open from this plan:**
  - the health ranges card on the web (its data is now in `/api/meta`);
  - a Go picker in the phone's history;
  - sparkline span.

## Where things stood before

| | Desktop (golive-server: web + top bar) | Phone (Go Live) |
|---|---|---|
| Listens to the Go | ✅ BlueZ, passive | ✅ BLE scan, passive |
| Stores readings | ✅ SQLite, every receiver, deduplicated | ⚠️ SQLite, **only its own**, no dedup |
| Data flow | ⬅️ receives phone pushes | ➡️ pushes every 15 min / Sync now; **never pulls** |
| History when offline | ✅ all of it | ⚠️ only what this phone heard |
| History online | ✅ | ✅ asks the server live (since today) |
| Trend ranges 1 h–1 y, same bucket sizes | ✅ | ✅ |
| Smoothing | ❌ raw bucket averages | ✅ EMA plus curved lines |
| Step back in time | ✅ (needs a restart) | ✅ |
| Daily view | Year calendar | Month calendar |
| Time in each band, receiver strip, Heard-by filter | ✅ | ✅ (online only) |
| Live tiles | 1-hour sparklines | 24-hour sparklines |
| Health-range explanations | Guidance text | Guidance and a ranges card with "now" |
| Several Gos | ✅ picker | ❌ locks to one ("Use a different Go") |
| Units | Per browser: auto / metric / imperial | Follow the Go, or manual |
| Temperature correction (Go setting) | ❌ never connects | ✅ via GATT |
| Export / import CSV | ✅ / ✅ (tagged by receiver) | ✅ / ❌ |
| Backup | Daily VACUUM snapshot | Google backup of a gzip copy |
| Ambient view | Top bar items | Ongoing notification |
| Pairing / admin | ✅ dashboard (tailnet or token) | ✅ scans or opens the link |

Logic implemented more than once today:

- **The decoder and bands/AQI:** Kotlin and Rust, plus AQI in JS. These are
  inherent to two native listeners and are kept in step by shared test
  vectors.
- **Daily summaries:** Rust, plus a Kotlin port as the offline fallback.
- **Buckets:** Rust, Kotlin and SQL in both stores.
- **Smoothing:** Kotlin only.
- **Dedup and desktop-wins:** Rust only. The phone has none.

## The gap that matters: data only flows one way

The phone sends, but never receives. So a phone shows the full history only
while it can reach the server, and two phones never see each other's
away-from-home readings offline. Making the receivers equal peers takes
**two-way sync through the server**, the hub every device can already reach
over Tailscale:

1. **Server change feed.**
   - `GET /api/changes?after=<seq>&limit=` returns rows in the order the
     server stored them, each with its receiver: desktop or a phone id.
   - Rows need a stable sequence number. Every insert or claim bumps a
     `seq` column (migration `VERSION = 3`, indexed), so a phone also learns
     when the desktop claims a row the phone had sent.
   - A phone asks for everything except its own receiver, or for everything:
     the simplest option, with dedup doing the rest.
2. **Phone store learns receivers and dedup** (`ReadingStore.VERSION = 4`):
   - Add a `receiver` column, where NULL means this phone, `0` means the
     desktop, and `n` means phone n.
   - Inserts follow the server's rule: same Go, same packet id, ±2 min means
     the same measurement, and the desktop's copy wins.
   - Move that rule into a small shared spec with test vectors that both
     `db.rs` and `ReadingStore` run.
3. **SyncWorker does both directions:**
   - push what's new here (as now);
   - then pull the feed after its server cursor, in batches, the first time
     the whole history.
   - Readings it pulls aren't pushed back: a phone only sends rows whose
     receiver is itself.
4. **Phone charts read the local store again.** Once the store holds
   everything, trends, the calendar, the receiver strip and the filter all
   work offline. The server queries added today stay only as a cold-start
   path, until the first pull finishes.
5. **Restore and backup:**
   - A new phone pairs, then pulls its history from the server. That's
     faster and more complete than Google backup, which can stay as a
     fallback.
   - The server's daily snapshot is the real backup for everyone.

Freshness: today a reading from away reaches the server up to 15 min late.
Optional: push straight after each new reading when the last push was over a
minute ago and a network is up. That costs roughly one small request a
minute.

## Presentation parity (smaller, independent)

- **Smoothing:** pick one. Either the web gets the app's EMA (ported to JS,
  using the same window and gap rules), or both show raw averages. Today the
  same data looks different in the two places.
- **Sparkline span:** use the same span on both: 24 h on the web like the
  app, or 1 h on both.
- **Daily calendar:** the year on the web and a month on the phone fit their
  screens. Keep both, but use the same colours and legend, and the same day
  detail (stats, band bar, Heard by, chart). That's mostly true already.
- **Health ranges card:** the phone's ranges table with the current band
  marked is better than the web's paragraph, so port it to the web Trends
  view.
- **Several Gos on the phone:** keep recording only the Go it's locked to
  (that's battery-friendly), but let history pick any Go the server knows,
  like the web's picker. This falls out of two-way sync.
- **Import on the phone:** not needed once sync exists. Leave it.
- **Temperature correction from the desktop:** possible through BlueZ GATT
  (pairing plus a short connection), but it breaks "the server never
  connects" and needs a bond. Recommend leaving it phone-only, while the
  dashboard shows the current correction once a phone reports it. That
  needs a small `POST /api/devices/<addr>` from the phone.

## Consolidation opportunities

- **One source of truth for bands, units and ranges.** The server already
  serves them at `/api/meta`, and the web uses that. The phone keeps its
  compiled copy, since it must work alone, but a shared JSON vector file
  (bands, AQI breakpoints, bucket sizes, dedup cases) can be checked by
  `cargo test` and by the app's unit tests, so drift fails a build.
- **One daily and series algorithm per platform.** With two-way sync, the
  phone computes from its own complete store, and the server endpoints serve
  the web and the top bar. The Kotlin daily port becomes primary instead of
  a fallback, and is held to the same vectors.
- **Retire one-off paths:**
  - the phone's live server queries for charts, which become cold-start
    only;
  - the "away" card's special fetch: the phone can show its own latest
    *pulled* reading (it pulls each sync, plus while the app is open).
- **Shared receiver colours and names:** defined in one place, the meta
  API, rather than copied into Theme.kt and style.css.

## Suggested order

1. Server: `seq` column and `/api/changes` (with tests). Optionally report
   the Go's correction and units from the phone.
2. Phone: receivers and dedup in `ReadingStore` (migration and tests), plus
   pull in `SyncWorker`, and charts back on the local store.
3. Shared vectors file for dedup, bands and buckets, run by both test suites.
4. Presentation: settle smoothing and sparkline span, port the ranges card
   to the web, add a Go picker to the phone's history.
5. Optional: near-live push.

## Decisions needed

- Should the phone pull **everything** (all receivers, full history: about
  30 MB a year per Go), or only a recent window, say the last year?
- Smoothing: should both smooth (the web gains EMA), or neither?
- Near-live push when on a network: yes or no?
- Temperature correction: keep it phone-only, with the dashboard showing
  it (recommended), or also allow changing it from the desktop?
