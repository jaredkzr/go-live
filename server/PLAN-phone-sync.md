# Plan: paired phones, and where each reading came from

Each phone running Go Live is paired with golive-server by scanning a QR code,
gets its own token, and sends its readings over Tailscale. The dashboard shows
which receiver heard each reading: **Desktop** (this machine's scanner) or a
named phone ("Pixel 8").


**Status, 2026-11-29:**
- **Server:** built and tested (48 tests). Checked against a copy of the real
  database on port 8788, and installed to `~/.cargo/bin`. It runs once the
  service restarts, and the migration to version 2 happens then. A copy from
  just before is in `~/.local/share/golive-server/golive-pre-v2.db`.
- **Android:** built and tested (44 tests). It isn't on the phone yet: that
  needs USB debugging.
- **Changed while building:** the app checks its pairing with `GET /api/me`.
  Imports ignore a file's `receiver` column: you pick the receiver for the
  whole file.

## Decisions

| | |
|---|---|
| Phones | Paired one at a time, each with its own token and name; any number of them |
| Pairing | **Pair this phone** in the phone's browser (over the tailnet), or a QR code from the desktop's dashboard |
| Admin | Your tailnet identity (through `tailscale serve`) or the admin token |
| Overlap | One row per measurement. The desktop's copy wins; between phones, the first to arrive keeps it |
| Dashboard | A receiver filter, marks on charts, the receiver on Live and in the top bar, a column in tables and CSV |
| Phone timing | A batch every ~15 min in the background, plus a **Sync now** button |
| First sync | The phone's full history |
| Imports | You pick the receiver for each import (Desktop or a paired phone); the 4,176 old desktop-app rows become Desktop |
| Network | Tailscale on the phone; the QR code carries the server's tailnet address |

## Identifying the Go (dedup)

A measurement is a row's (Go, packet id, time ±2 min). For the Go, the
server already uses its Bluetooth address, and that's the right ID:

- **BlueZ reports it as `public`** (`10:BD:A3:E5:10:1A`). A public address is
  burned into the ESP32 at the factory and never changes. Every receiver, this
  desktop and any phone, sees the same address. It isn't a rotating private
  address.
- **The broadcast carries no serial number.** It has only the BTHome data, the
  units, and the name "AirGradient Go 1018". As far as I know, AirGradient
  derives the serial from the same chip MAC anyway.

So no firmware change and no new key: the address already *is* the device ID.
Two things guard this:

- the server uppercases addresses from every source;
- the test plan checks that a phone's readings of the Go dedupe against the
  desktop's (duplicates > 0 where both were in range).

If that check fails, the fallback is to add the chip ID to the scan
response's manufacturer data (firmware plus decoder changes), and that would
be a separate change.

## Server (golive-server)

1. **Phones table** (migration `VERSION = 2`): `phones(id, name, token_hash,
   paired_at, last_push, revoked_at)`.
   - The server stores only a SHA-256 of each token (adds the `sha2` crate),
     and shows the token once, at pairing.
2. **Readings carry their receiver**, in the same migration:
   - a `phone_id` column, where NULL means the desktop's scanner, replaces
     `source`;
   - existing `ble`, `import` and `phone` rows all become Desktop, which is
     correct: no phone has pushed yet, and the only import was the old
     desktop app's file.
   - The API reports `receiver: {"kind": "desktop"}` or `{"kind": "phone",
     "id": 3, "name": "Pixel 8"}`.
3. **Overlap:**
   - When the desktop stores a measurement a phone already sent, the row is
     rewritten as Desktop, with the desktop's RSSI.
   - A phone's push that matches an existing row (from the desktop or another
     phone) is a duplicate.
   - Tests cover each order.
4. **Tokens and what they allow:**
   - **Admin:** pair, rename and revoke phones, and import. Either of two
     things grants it:
     - the request came through `tailscale serve`, from a login listed in a
       new config setting, `admins`;
     - the admin token (the one in the config), for the LAN address and
       scripts. The browser keeps it in localStorage, as it does now for
       import.

     A request counts as through `tailscale serve` only when its peer is
     127.0.0.1 and it carries `Tailscale-User-Login`. Checked on 2026-11-29:
     serve adds that header, replaces any copy the device sent, and connects
     from 127.0.0.1. LAN clients connect from 192.168.0.x, so a header they
     send counts for nothing. `GET /api/me` says whether this browser has
     admin.
   - **Phone token:** `POST /api/readings` and `GET /api/phone`, which returns
     the phone's own name and last sync, so the app can check it's paired.
   - **Removed phone:** its token gets 401 and the app shows "Unpaired". Its
     readings stay, under its name.
5. **Pairing API (admin):**
   - `POST /api/phones {name}` returns the id, the token, a pair URL, and the
     QR code as SVG, made on the server with the `qrcode` crate.
   - `GET /api/phones` lists them, with readings and last sync.
   - `PATCH` renames, and `DELETE` revokes. Re-pairing a phone issues a new
     token for the same phone id.
6. **Browser pairing:** on the phone, the dashboard's Data → Phones shows
   **Pair this phone** when the visitor is an admin (normally because you're
   on the tailnet).
   - The name is prefilled from the phone's model (Chrome's
     `userAgentData`) and can be edited.
   - The pair URL is created as below, and the button opens it, launching
     Go Live to confirm.
   - On a desktop browser, the same action shows the QR code instead.
6b. **Pair URL:** `golive://pair?v=1&url=<server>&id=<id>&name=<name>&token=<token>`.
   - `<server>` is a new config setting `phone_url`, defaulting to
     `https://<host>.<tailnet>.ts.net`. That way the code is right even
     when the dashboard was opened over the LAN.
7. **Receiver filter in the API:** `receiver=all|desktop|phones|<phone id>` on
   `/api/readings`, `/api/series`, `/api/daily`, `/api/export.csv` and
   `/api/latest`.
   - Series buckets gain a count for each receiver.
   - Daily days gain measured time for each receiver.
8. **Import:** `POST /api/import?receiver=desktop|<phone id>`, required.
9. **CSV export:** adds a `receiver` column (Desktop or the phone's name) at
   the end.
10. **Dashboard (`web/`):**
    - **Phones** (a section of Data):
      - the paired phones, with last sync and reading counts;
      - **Pair a phone**: give it a name, and the QR code appears. A note
        says the code works only once and holds the phone's key;
      - rename and remove.
    - **Filter:** an All / Desktop / Phones / each phone switch in the filter
      row, remembered between visits.
    - **Charts:** a thin strip under the Trends and day charts showing, for
      each bucket, which receivers heard it.
      - Each receiver gets its own colour, in a fixed order (Desktop first,
        then phones in pairing order), with a labelled legend.
      - A bucket heard by more than one receiver is marked Mixed.
      - The tooltip names the receivers, with counts.
    - **Daily:** the day detail shows time by receiver ("Pixel 8: 2 h 10 min").
    - **Live:** "Heard here" or "Via Pixel 8 · synced 4 min ago".
    - **Tables:** a Receiver column.
    - **Import:** a receiver choice next to the file picker.
11. **Top bar:** one line in each menu, between Open dashboard and Quit:
    "Heard here" or "Via Pixel 8, 4 min ago".
12. **Tests** for:
    - the migration;
    - token hashing and scopes (an admin token can't push, a phone token can't
      pair, a removed phone gets 401);
    - tailnet admin: allowed from loopback with a listed login, refused from a
      LAN peer with the same header, and refused for an unlisted login;
    - the overlap rules;
    - the receiver filters and counts;
    - the pair URL.
    Docs: README, CLAUDE.md, API reference.

## Android (sh.kizer.golive)

1. **Manifest and dependencies:**
   - `INTERNET`;
   - `androidx.work:work-runtime-ktx`;
   - `com.google.android.gms:play-services-code-scanner`. Google Play
     services provides the scanner screen, so the app needs no camera
     permission.
   - An intent filter for `golive://pair`, so scanning the code with the
     phone's own camera app works too, even without Play services.
2. **Pairing:**
   - Settings → Server sync → **Scan pairing code**, or open the link from
     the camera;
   - a confirmation: "Pair with <host>.<tailnet>.ts.net as Pixel 8?";
   - the app saves the URL, id, name and token, then checks with
     `GET /api/phone` and shows "Paired as Pixel 8";
   - **Unpair** forgets it all on the phone (remove it on the dashboard to
     revoke the token).
   - `PairLink` (pure Kotlin, tested) parses and validates the link: `v=1`,
     an https URL, and a token in the right format.
3. **`ReadingStore`:** `afterRowid(rowid, limit)` returns `(rowid, Reading)`
   pairs, oldest first.
   - The cursor is the SQLite rowid, so readings restored from a backup are
     still sent.
   - It resets to 0 if it's past the highest rowid (after Delete all), or when
     pairing with a different server, so the full history goes there too.
4. **`Upload` (pure Kotlin, unit-tested):** encodes JSON batches, parses
   `{accepted, duplicates, rejected}`, and turns HTTP results into outcomes:
   - 2xx: move the cursor on;
   - 401: unpaired;
   - 400 or 413: bad batch;
   - anything else: retry later.
5. **`SyncWorker` (WorkManager):**
   - sends batches of 1,000 readings with the phone's token;
   - moves the cursor on after each successful batch, so an interrupted first
     sync picks up where it stopped;
   - runs as periodic unique work every 15 min, only when there's a network
     connection, with backoff;
   - **Sync now** enqueues a run straight away under the same unique name,
     so runs never overlap;
   - turning sync off or unpairing cancels both.
6. **Settings → "Server sync":**
   - before pairing: Scan pairing code;
   - after pairing:
     - "Paired as Pixel 8 with <host>";
     - a Send readings switch;
     - **Sync now**;
     - a status line: "Last sync 4 min ago · 1,234 sent", "Sending history…
       12,000 of 84,000", "Can't reach the server (Tailscale on?)" or
       "Unpaired: scan a new code";
     - Unpair.
   - The token stays in the app's private SharedPreferences, excluded from
     cloud backup so it never leaves the phone.
7. `BootReceiver` and app start re-enqueue the periodic work when sync is on.
8. **Tests:** JVM unit tests for `PairLink`, encoding, outcomes and the
   cursor reset. The README and CLAUDE.md get a sync section.

## Order and checks

1. **Server:** migration, phones and tokens, overlap, filter API, then the
   dashboard. Check it against a copy of the real database on port 8788,
   then install. The service restart (`sudo systemctl restart
   golive-server`) is yours to run.
2. **Android:** build and run the unit tests, then install the debug build
   with `adb -s <phone>` over USB debugging. Then:
   - pair from the phone's browser (Pair this phone), and try the QR code
     too;
   - press Sync now;
   - check that the history arrives, that readings from away show the phone's
     name, and that readings heard by both counted as duplicates (the dedup
     check above).
3. **Commits:** in each repo, only when you ask. The Android repo has an
   `origin` remote, and nothing gets pushed without your say.

## Not in scope

- Phones sending the Go's display units: the desktop learns them from the
  scan response.
- Several Gos at once: the dashboard follows the Go picker, as now.
- Pairing over the LAN without Tailscale.
