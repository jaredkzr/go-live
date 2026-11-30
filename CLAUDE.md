# CLAUDE.md

One repository holding two receivers for the AirGradient Go. Each one has its
own CLAUDE.md:

- `server/`: golive-server (Rust): BlueZ scanner, SQLite, the web dashboard
  (`server/web/`), and the top bar. Run `cargo` from `server/`.
- `android/`: the Go Live app (Kotlin). Run Gradle from `android/` with
  `JAVA_HOME=~/android-studio/jbr`, because the system JDK has no compiler.
- `docs/`: cross-cutting plans. `docs/common-code.md` lists the logic that
  exists in both (decoder, bands and AQI, buckets, dedup, daily, CSV, the
  sync protocol). Change one copy and you must change the others in the same
  commit.

The installed server runs from `~/.cargo/bin/golive-server`, not from this
tree: changes take effect after `cargo install --path server` and a service
restart. Update the phone with `adb install -r` only: uninstalling erases
its history.
