# CLAUDE.md

See [README.md](README.md) for what the app does and how to build it.

- Kotlin + Jetpack Compose (Material 3), application ID `sh.kizer.golive`,
  minSdk 31 (BLUETOOTH_SCAN with `neverForLocation`, no location permission).
- Keep the BTHome decoder (`Bthome.kt`) in step with the firmware's
  `products/go/main/go_bthome.cpp` and kizer.sh's `go-viewer/bthome.js`;
  the tests share the firmware's vectors.
- Pure logic (decoder, filter, buckets, axis ticks, CSV, backup format) has
  JVM unit tests; keep Android types out of it.
- Server sync (`Sync.kt`, `ServerSync.kt`) speaks golive-server's
  `/api/readings` and pairing link (`../golive-server`, `src/pairing.rs` and
  `api.rs`): keep them in step. The sync cursor is the readings table's
  rowid, so don't renumber rows outside `clear()`.
- Bump `ReadingStore.VERSION` with an `onUpgrade` migration for any schema
  change: the database holds a year of the user's data.
