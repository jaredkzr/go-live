# Go Live

Records the AirGradient Go's BTHome broadcasts, and shows them as history.
There are two receivers, and either one can hear the Go:

| Folder | What it is |
|---|---|
| [`android/`](android) | **Go Live**, the Android app (Kotlin, Compose). It listens to the Go, keeps its own store, and syncs with the server. |
| [`server/`](server) | **golive-server**, the Linux desktop receiver (Rust). It listens over BlueZ, stores every receiver's readings in SQLite, and serves the web dashboard and the top bar over the LAN and Tailscale. |
| [`shared/`](shared) | What both share: `spec.json` (bands, AQI, buckets, colours…, generated into each at build time) and `vectors/`, test cases both test suites run. |
| [`docs/`](docs) | Plans that span both: phone sync, parity, shared code. |

Phones pair with the server by QR code or link. Each one pushes what it
hears and pulls everything else, so every receiver shows the same history.
The desktop's copy of a measurement wins.

## Build and test

```sh
cd server && cargo test && cargo install --path .     # then: sudo deploy/install.sh
cd android && ./gradlew testDebugUnitTest assembleDebug
```

Gradle needs a full JDK, such as Android Studio's (`JAVA_HOME=~/android-studio/jbr`).
