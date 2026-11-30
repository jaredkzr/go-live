# CLAUDE.md

One repository holding two receivers for the AirGradient Go. Each one has its
own CLAUDE.md:

- `server/`: golive-server (Rust): BlueZ scanner, SQLite, the web dashboard
  (`server/web/`), and the top bar. Run `cargo` from `server/`.
- `android/`: the Go Live app (Kotlin). Run Gradle from `android/` with
  `JAVA_HOME=~/android-studio/jbr`, because the system JDK has no compiler.
- `shared/`: `spec.json` holds the constants both use (generated into Rust,
  Kotlin and the web's CSS at build time), and `vectors/` holds test cases
  both test suites run. A behaviour change touches the vectors and both
  implementations in one commit; see `docs/common-code.md`.
- `docs/`: cross-cutting plans.

The installed server runs from `~/.cargo/bin/golive-server`, not from this
tree: changes take effect after `cargo install --path server` and a service
restart. Update the phone with `adb install -r` only: uninstalling erases
its history.
