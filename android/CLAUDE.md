# CLAUDE.md

See [README.md](README.md) for what the app does and how to build it.

- Kotlin + Jetpack Compose (Material 3), application ID `sh.kizer.golive`,
  minSdk 31 (BLUETOOTH_SCAN with `neverForLocation`, no location permission).
- Constants shared with golive-server come from `../shared/spec.json`: the
  `generateSpec` Gradle task writes `Spec.kt` into `build/generated/spec`.
  Edit the JSON, never `Spec.kt`. `VectorsTest` runs `../shared/vectors`,
  which golive-server's tests run too: decoder (from the firmware's
  `go_bthome.cpp` vectors), bands, formatting, buckets, dedup, daily, CSV,
  pairing, and the server's push and changes answers.
- Pure logic (decoder, filter, buckets, axis ticks, CSV, backup format) has
  JVM unit tests; keep Android types out of it.
- Server sync (`Sync.kt`, `ServerSync.kt`) speaks golive-server's
  `/api/readings`, `/api/changes` and pairing link (`../server`); the
  shared vectors pin all three. Charts read only the local store, which
  holds every receiver's readings after the first pull. The sync cursor is the readings table's
  rowid, so don't renumber rows outside `clear()`.
- Bump `ReadingStore.VERSION` with an `onUpgrade` migration for any schema
  change: the database holds a year of the user's data.
