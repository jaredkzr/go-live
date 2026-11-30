//! Settings in `~/.config/golive-server/config.toml`, written with defaults
//! and a fresh write token on first run.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    /// Address to serve on. 0.0.0.0 reaches the LAN and the tailnet;
    /// `tailscale serve` proxies HTTPS to it on 127.0.0.1.
    pub listen: String,
    /// The SQLite database; backups go in `backups/` next to it.
    pub db: PathBuf,
    /// Bearer token for writes (phone pushes, CSV imports).
    pub token: String,
    /// Daily database snapshots to keep.
    #[serde(default = "default_backups")]
    pub backups: usize,
    /// What `golive-server tray` puts in the top bar, left to right: metric
    /// keys (pm25, pm1, pm10, co2, temperature, humidity, battery).
    #[serde(default = "default_tray")]
    pub tray: Vec<String>,
    /// Tailscale logins with admin rights (pairing phones, importing) when
    /// they come through `tailscale serve`, with no token needed.
    #[serde(default)]
    pub admins: Vec<String>,
    /// The address phones send to, put in pairing links. Unset, it is the
    /// address the dashboard was opened at through `tailscale serve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_url: Option<String>,
}

fn default_backups() -> usize {
    7
}

fn default_tray() -> Vec<String> {
    ["pm25", "co2", "temperature"].map(String::from).to_vec()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("golive-server/config.toml")
}

fn default_db() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("golive-server/golive.db")
}

/// 128 random bits as hex.
fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Config {
    /// Where the dashboard is on this machine: the listen address, with a
    /// wildcard host read as loopback.
    pub fn local_addr(&self) -> String {
        let (host, port) = self.listen.rsplit_once(':').unwrap_or((self.listen.as_str(), "8787"));
        let host = match host {
            "0.0.0.0" | "" => "127.0.0.1",
            "[::]" => "[::1]",
            h => h,
        };
        format!("{host}:{port}")
    }

    /// Reads the config, creating it (readable only by its owner) if missing.
    pub fn load_or_create(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = Config {
                    listen: "0.0.0.0:8787".into(),
                    db: default_db(),
                    token: new_token().map_err(|e| format!("can't make a token: {e}"))?,
                    backups: default_backups(),
                    tray: default_tray(),
                    admins: Vec::new(),
                    phone_url: None,
                };
                config.write(path)?;
                eprintln!("Wrote {}", path.display());
                Ok(config)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::io::Write;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}
