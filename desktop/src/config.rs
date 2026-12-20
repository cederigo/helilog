//! Persisted user config: `%APPDATA%\HeliLog\config.toml` on Windows,
//! `$XDG_CONFIG_HOME/HeliLog/config.toml` (or `~/.config/HeliLog`) elsewhere.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_API_BASE_URL: &str = "http://localhost:3000";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Backend server root, without the `/api` suffix (matches `VITE_API_URL`).
    /// Only used by the Settings connection test; the dashboard reads the local db.
    pub api_base_url: String,
    /// Local SQLite database the desktop reads and owns (schema migrations run at
    /// startup). Defaults to `<config dir>/helilog.db`.
    #[serde(default = "default_db_path")]
    pub db_path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_base_url: DEFAULT_API_BASE_URL.to_owned(),
            db_path: default_db_path(),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Load config from disk, falling back to defaults on any error.
    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|raw| toml::from_str::<Config>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, serialized)
    }
}

fn config_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("HeliLog")
}

/// `<config dir>/helilog.db` — the desktop's own database file.
fn default_db_path() -> PathBuf {
    config_dir().join("helilog.db")
}

/// `<config dir>/imports` — where each import's raw files are saved
/// (`<id>_<format>/` per import; see `crate::import::service`).
pub fn imports_dir() -> PathBuf {
    config_dir().join("imports")
}
