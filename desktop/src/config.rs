//! Persisted user configuration and data-directory resolution.
//!
//! All persistent desktop state lives under a single `data_dir`:
//! - `<data_dir>/config.toml` — optional user overrides
//! - `<data_dir>/helilog.db` — SQLite database (plus `-wal` / `-shm` sidecars)
//! - `<data_dir>/imports/` — raw files saved for each import (`<id>_<format>/`)
//!
//! Resolution order for `data_dir`:
//! 1. `HELILOG_DATA_DIR` env var (when set and non-empty). In this mode the real
//!    OS config directory is never read or written — ideal for dev runs, tests,
//!    and the headless Rune visual loop.
//! 2. OS config dir: `%APPDATA%\HeliLog` on Windows, `$XDG_CONFIG_HOME/HeliLog`
//!    (or `~/.config/HeliLog`) elsewhere.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ui::theme;

/// Environment variable that overrides the entire desktop data directory
/// (`config.toml`, `helilog.db`, and `imports/`).
pub const DATA_DIR_ENV: &str = "HELILOG_DATA_DIR";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Resolved runtime directory holding `config.toml`, the default db, and `imports/`.
    #[serde(skip)]
    pub data_dir: PathBuf,
    /// Local SQLite database the desktop reads and owns (schema migrations run at
    /// startup). Defaults to `<data_dir>/helilog.db`.
    #[serde(default)]
    pub db_path: PathBuf,
    /// Active UI theme identifier (see [`crate::ui::theme::BUILTIN_THEMES`]).
    /// Defaults to `"logo-700-dark"`.
    #[serde(default = "default_theme")]
    pub theme: String,
}

fn default_theme() -> String {
    theme::DEFAULT_THEME_ID.to_owned()
}

impl Default for Config {
    fn default() -> Self {
        Self::for_data_dir(default_data_dir())
    }
}

impl Config {
    /// Build a default config rooted at `data_dir` (no disk read).
    pub fn for_data_dir(data_dir: PathBuf) -> Self {
        let db_path = data_dir.join("helilog.db");
        Self {
            data_dir,
            db_path,
            theme: theme::DEFAULT_THEME_ID.to_owned(),
        }
    }

    /// Path to `config.toml` inside this config's `data_dir`.
    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.toml")
    }

    /// `<data_dir>/imports` — where each import's raw files are saved
    /// (`<id>_<format>/` per import; see `crate::import::service`).
    pub fn imports_dir(&self) -> PathBuf {
        self.data_dir.join("imports")
    }

    /// `<data_dir>/model_photos` — where uploaded model photos are stored
    /// (`<model_id>_<unique>.<ext>`).
    pub fn model_photos_dir(&self) -> PathBuf {
        self.data_dir.join("model_photos")
    }

    /// Load config from the resolved `data_dir` (`HELILOG_DATA_DIR` if set and
    /// non-empty, otherwise the OS config dir), falling back to defaults on any error.
    pub fn load() -> Self {
        Self::load_from(resolve_data_dir())
    }

    /// Load config from an explicit `data_dir` without touching the OS config dir.
    pub fn load_from(data_dir: PathBuf) -> Self {
        let defaults = Self::for_data_dir(data_dir.clone());
        let config_path = defaults.config_path();
        let mut cfg = fs::read_to_string(config_path)
            .ok()
            .and_then(|raw| toml::from_str::<Config>(&raw).ok())
            .unwrap_or(defaults);
        cfg.data_dir = data_dir;
        if cfg.db_path.as_os_str().is_empty() {
            cfg.db_path = cfg.data_dir.join("helilog.db");
        }
        cfg.theme = theme::normalize_theme_id(&cfg.theme).to_owned();
        cfg
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = self.config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, serialized)
    }
}

/// Resolve the runtime data directory: `HELILOG_DATA_DIR` if set and non-empty,
/// else the OS config directory.
pub fn resolve_data_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os(DATA_DIR_ENV)
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    default_data_dir()
}

/// The default OS config directory (`%APPDATA%\HeliLog` on Windows,
/// `$XDG_CONFIG_HOME/HeliLog` or `~/.config/HeliLog` elsewhere).
pub fn default_data_dir() -> PathBuf {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_from_uses_explicit_data_dir_and_derives_paths() {
        let dir = PathBuf::from("/tmp/helilog-nonexistent-config-test-xyz");
        let cfg = Config::load_from(dir.clone());
        assert_eq!(cfg.data_dir, dir);
        assert_eq!(cfg.db_path, dir.join("helilog.db"));
        assert_eq!(cfg.imports_dir(), dir.join("imports"));
        assert_eq!(cfg.config_path(), dir.join("config.toml"));
    }

    #[test]
    fn load_from_ignores_legacy_api_base_url_and_sets_data_dir() {
        let dir = std::env::temp_dir().join(format!("helilog-cfg-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let custom_db = dir.join("custom.db");
        fs::write(
            dir.join("config.toml"),
            format!(
                "api_base_url = \"http://localhost:3000\"\ndb_path = '{}'\n",
                custom_db.display()
            ),
        )
        .expect("write config");

        let cfg = Config::load_from(dir.clone());
        assert_eq!(cfg.data_dir, dir);
        assert_eq!(cfg.db_path, custom_db);
        assert_eq!(cfg.imports_dir(), dir.join("imports"));
        assert_eq!(cfg.theme, theme::DEFAULT_THEME_ID);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_reload_persists_theme_selection() {
        let dir = std::env::temp_dir().join(format!(
            "helilog-cfg-theme-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let mut cfg = Config::for_data_dir(dir.clone());
        cfg.theme = theme::THEME_GOOSKY_LIGHT_ID.to_owned();
        cfg.save().expect("save config");

        let reloaded = Config::load_from(dir.clone());
        assert_eq!(reloaded.theme, theme::THEME_GOOSKY_LIGHT_ID);
        assert_eq!(reloaded.db_path, dir.join("helilog.db"));

        // Partial config.toml with only `theme` must still derive `db_path` from `data_dir`,
        // never falling back to the real OS config directory.
        fs::write(dir.join("config.toml"), "theme = \"goosky-dark\"\n").expect("write partial");
        let partial = Config::load_from(dir.clone());
        assert_eq!(partial.theme, theme::THEME_GOOSKY_DARK_ID);
        assert_eq!(partial.db_path, dir.join("helilog.db"));

        let _ = fs::remove_dir_all(&dir);
    }
}
