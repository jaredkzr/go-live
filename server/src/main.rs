//! golive-server: records an AirGradient Go's BTHome v2 broadcast in SQLite
//! and serves a dashboard and API on the LAN and the tailnet.

mod api;
mod backup;
mod ble;
mod bthome;
mod config;
mod csv;
mod daily;
mod db;
mod live;
mod metric;
mod pairing;
mod recorder;
mod spec;
mod topbar;
mod tray;
mod trend;
#[cfg(test)]
mod vectors;

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use chrono::Local;

use config::Config;
use db::Db;
use live::{Event, Live};
use recorder::Recorder;

const USAGE: &str = "\
Usage: golive-server [--config FILE] [serve | print | import FILE.csv [PHONE_ID] | token | tray | open]

Records an AirGradient Go's BTHome broadcast and serves a dashboard.

  serve          Listen for the Go and serve the dashboard (default).
  print          Print each new measurement heard; stores nothing.
  import FILE [PHONE_ID]
                 Import a Go Live CSV export into the database, as heard by
                 this desktop or by the paired phone PHONE_ID.
  token          Print the admin token (pairing phones, importing).
  tray           Show the latest readings in the GNOME top bar (needs a
                 running server); their menus open the dashboard.
  open           Open the dashboard in the default browser.

The config defaults to ~/.config/golive-server/config.toml and is created on
first run; GOLIVE_SERVER_CONFIG overrides the path.";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path =
        std::env::var_os("GOLIVE_SERVER_CONFIG").map(PathBuf::from).unwrap_or_else(config::default_path);
    if args.first().map(String::as_str) == Some("--config") && args.len() >= 2 {
        config_path = PathBuf::from(args.remove(1));
        args.remove(0);
    }
    let command: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(command[..], ["print"]) {
        print_readings();
        return;
    }
    let config = Config::load_or_create(&config_path).unwrap_or_else(|e| fail(&e));
    match command[..] {
        [] | ["serve"] => serve(config),
        ["import", file] => import(&config, file, None),
        ["import", file, phone] => {
            let id = phone.parse().unwrap_or_else(|_| fail(&format!("{phone:?} isn't a phone id")));
            import(&config, file, Some(id))
        }
        ["token"] => println!("{}", config.token),
        ["tray"] => tray(&config),
        ["open"] => {
            let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
            if let Some(mut child) = topbar::open(&format!("http://{}/", config.local_addr()), token) {
                let _ = child.wait();
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("golive-server: {msg}");
    std::process::exit(1);
}

fn open_db(config: &Config) -> Db {
    Db::open(&config.db).unwrap_or_else(|e| fail(&format!("{}: {e}", config.db.display())))
}

fn tray(config: &Config) {
    let mut metrics = Vec::new();
    for key in &config.tray {
        match metric::Metric::from_key(key) {
            Some(m) => metrics.push(m),
            None => fail(&format!("tray: unknown metric {key:?}")),
        }
    }
    topbar::run(config.local_addr(), metrics);
}

fn import(config: &Config, file: &str, phone: Option<i64>) {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| fail(&format!("{file}: {e}")));
    let db = open_db(config);
    if let Some(id) = phone
        && !matches!(db.read().and_then(|r| r.phone(id)), Ok(Some(_)))
    {
        fail(&format!("there's no phone {id}: see /api/phones"));
    }
    match api::import_csv(&db, &text, phone) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
        Err(e) => fail(&e),
    }
}

/// Feeds scanner events to the recorder, stores what's new and tells open
/// dashboards. Runs on its own thread: the scanner and SQLite both block.
fn record(db: Db, live: Arc<Live>, rx: mpsc::Receiver<ble::Event>) {
    let mut recorder = Recorder::default();
    match db.read().and_then(|r| {
        r.devices()?
            .into_iter()
            .map(|d| r.latest(Some(&d.address), db::Receiver::Desktop))
            .collect::<rusqlite::Result<Vec<_>>>()
    }) {
        Ok(latest) => latest.iter().flatten().for_each(|r| recorder.seed(r)),
        Err(e) => eprintln!("Couldn't read the latest readings: {e}"),
    }
    for event in rx {
        match event {
            ble::Event::Status(s) => {
                let s = live::Scanner::from(&s);
                eprintln!("Scanner: {}", s.detail);
                live.set_scanner(s);
            }
            ble::Event::Device(u) => {
                let out = recorder.apply(u, Local::now().timestamp_millis());
                let store = db.write();
                if let Some(d) = out.device {
                    if let Err(e) = store.update_device(&d) {
                        eprintln!("Couldn't store device {}: {e}", d.address);
                    }
                    live.send(Event::Device(d));
                }
                if let Some(r) = out.reading {
                    match store.insert(&r) {
                        Ok(db::Stored::New | db::Stored::Claimed) => live.send(Event::Reading(r)),
                        Ok(db::Stored::Duplicate) => {}
                        Err(e) => eprintln!("Couldn't store a reading: {e}"),
                    }
                }
            }
        }
    }
}

/// How long open requests get to finish once asked to stop.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

fn serve(config: Config) {
    let db = open_db(&config);
    let live = Arc::new(Live::new());

    let (tx, rx) = mpsc::channel();
    ble::spawn(tx, || {});
    {
        let (db, live) = (db.clone(), live.clone());
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || record(db, live, rx))
            .unwrap_or_else(|e| fail(&e.to_string()));
    }

    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|e| fail(&e.to_string()));
    runtime.block_on(async move {
        // Snapshot at start and then hourly; each run writes at most one a day.
        let (backup_db, keep) = (db.clone(), config.backups);
        tokio::spawn(async move {
            loop {
                let db = backup_db.clone();
                match tokio::task::spawn_blocking(move || backup::run(&db, keep)).await {
                    Ok(Ok(Some(path))) => eprintln!("Backed up to {}", path.display()),
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => eprintln!("Backup failed: {e}"),
                    Err(e) => eprintln!("Backup failed: {e}"),
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        });

        let state = api::AppState {
            db,
            live,
            token: config.token.as_str().into(),
            admins: config.admins.clone().into(),
            phone_url: config.phone_url.as_deref().map(Into::into),
        };
        let listener = tokio::net::TcpListener::bind(&config.listen)
            .await
            .unwrap_or_else(|e| fail(&format!("can't listen on {}: {e}", config.listen)));
        eprintln!("Serving on http://{}", config.listen);
        // The peer address tells `tailscale serve` (loopback) from the LAN.
        let server = axum::serve(listener, api::router(state).into_make_service_with_connect_info::<std::net::SocketAddr>())
            .with_graceful_shutdown(shutdown());
        // Open dashboards hold a live stream (/api/live) that never ends on its
        // own, so a graceful shutdown would wait for them forever: give
        // requests in flight a moment, then exit.
        tokio::select! {
            r = server => r.unwrap_or_else(|e| fail(&e.to_string())),
            _ = async {
                shutdown().await;
                tokio::time::sleep(SHUTDOWN_GRACE).await;
            } => eprintln!("Closed the connections still open"),
        }
    });
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending().await } } => {}
    }
}

/// Prints new measurements as the recorder would store them.
fn print_readings() {
    let (tx, rx) = mpsc::channel();
    ble::spawn(tx, || {});
    let mut recorder = Recorder::default();
    for event in rx {
        match event {
            ble::Event::Status(s) => eprintln!("{}", live::Scanner::from(&s).detail),
            ble::Event::Device(u) => {
                let Some(r) = recorder.apply(u, Local::now().timestamp_millis()).reading else { continue };
                let mut line = format!("{}  {}  #{}", Local::now().format("%H:%M:%S"), r.device, r.packet_id);
                for m in metric::Metric::ALL {
                    if let Some(v) = r.value(m) {
                        line += &format!("  {} {}", m.label(), m.format_with_unit(v, Default::default()));
                    }
                }
                if let Some(rssi) = r.rssi {
                    line += &format!("  {rssi} dBm");
                }
                println!("{line}");
            }
        }
    }
}
