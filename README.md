# Go Live

Android app that records an AirGradient Go's readings in the background, for
long-term trends. It listens for the Go's BTHome v2 broadcast and never
connects, so the Go keeps sleeping between measurements in Portable Sleep.

The broadcast needs the custom Go firmware
([jaredkzr/firmware-core](https://github.com/jaredkzr/firmware-core));
stock AirGradient firmware doesn't send it. The web version is
<https://kizer.sh/go-viewer/> (foreground only).

## How it works

- `ScanService` is a foreground service (type `connectedDevice`) with a
  persistent notification showing the latest reading. It runs a low-power BLE
  scan filtered in the Bluetooth controller on the BTHome service data (and,
  once paired, the Go's address), so it keeps scanning with the screen off
  and the phone sleeps between matches. The scan is restarted every 25 min
  so the system doesn't demote it.
- `BootReceiver` resumes collecting after a reboot or an app update.
- `Repository` locks onto the first broadcast that looks like a Go, drops
  repeats (`ReadingFilter`: connect-window rebroadcasts reuse the packet id)
  and stores one row per measurement in SQLite (`ReadingStore`), about one a
  minute: ~525k rows and ~30 MB a year.
- Charts aggregate in SQL per bucket (`TrendRange`: 5 min for 24 h up to a
  day for 1 y) and show the average with a min–max band.
- Cloud backup excludes the database (over the 25 MB limit); `Backup` writes
  a gzipped CSV copy to `files/backup/` once a day, and a fresh install
  restores from it. Settings exports everything as CSV.

## Server sync

Paired with [golive-server](../golive-server), the app sends its readings
there over Tailscale. That puts readings from away from home on the same
dashboard as the desktop's.

- **Pairing:**
  - On the phone, open the dashboard's Data → Phones → **Pair this phone**.
  - Or, in Settings → Server sync, tap **Scan pairing code** and scan the QR
    code the dashboard shows. Google Play services draws the scanner, so the
    app has no camera permission.
  - Either way the app gets a `golive://pair?v=1&url=…&id=…&name=…&token=…`
    link and asks to confirm. The phone's token is kept only in
    `server_sync.xml`, which backups and device transfers leave out.
- **Two-way:** each run pushes this phone's new readings, then pulls
  everything else from `/api/changes`: the desktop's readings, other
  phones', and the desktop's claims on readings this phone sent. Both
  directions are gzip-compressed.
  - The store records each reading's receiver (`receiver`: NULL is this
    phone, 0 the desktop, n phone n) and dedups as the server does.
  - So history, the calendar and the Heard-by strip work offline, and show
    the same data as the dashboard.
  - Before the first pull finishes, charts ask the server directly.
  - Lines are not smoothed, here or on the dashboard.
- **Sending:** `ServerSync` posts gzip batches of 1,000 of its own readings to
  `/api/readings`.
  - A cursor over the readings' rowids moves on after each batch the server
    takes. So the first sync carries the whole history, an interrupted one
    picks up where it stopped, and readings restored from a backup still go.
  - WorkManager runs it every 15 min with a network connection. **Sync now**
    runs it at once.
  - A 401 means the phone was removed or paired again on the server. Sending
    stops until a new code is scanned.
- `Sync.kt` holds the pure parts (link parsing, JSON, outcomes), with JVM
  tests.

## Build & test

```sh
JAVA_HOME=~/android-studio/jbr ./gradlew testDebugUnitTest assembleDebug lintDebug
```

Gradle needs Android Studio's JDK. `adb` is `~/Android/Sdk/platform-tools/adb`;
pass `-s <serial>` because the emulator is often connected too. The emulator
can't hear the Go, so test scanning on a phone.
