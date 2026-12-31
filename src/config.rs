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
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::theme::{
    self, AppearanceMode, FontFamily, FontSize, Palette, Rgb, ThemeMode, ThemeSeeds, ThemeSpec,
    Typography,
};

/// Environment variable that overrides the entire desktop data directory
/// (`config.toml`, `helilog.db`, and `imports/`).
pub const DATA_DIR_ENV: &str = "HELILOG_DATA_DIR";

/// Reverse-DNS desktop application identifier (Wayland `app_id`, X11 `WM_CLASS`,
/// Linux D-Bus `org.freedesktop.Application` name, and single-instance base ID).
pub const APP_ID: &str = "com.helilog.app";

/// Persisted hex representation of the custom color seeds for one polarity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedSeeds {
    #[serde(default)]
    pub background: String,
    /// Optional explicit card surface hex (`None` = derive automatically from `background`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    /// Optional explicit border/divider hex (`None` = derive automatically from surface).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    #[serde(default)]
    pub foreground: String,
    #[serde(default)]
    pub primary: String,
    #[serde(default)]
    pub secondary: String,
}

impl SerializedSeeds {
    pub fn from_theme_seeds(seeds: ThemeSeeds) -> Self {
        Self {
            background: seeds.background.to_hex(),
            card: seeds.card.map(Rgb::to_hex),
            border: seeds.border.map(Rgb::to_hex),
            foreground: seeds.foreground.to_hex(),
            primary: seeds.primary.to_hex(),
            secondary: seeds.secondary.to_hex(),
        }
    }

    pub fn resolve_with_fallback(&self, fallback: ThemeSeeds) -> ThemeSeeds {
        ThemeSeeds {
            background: Rgb::from_hex(&self.background).unwrap_or(fallback.background),
            card: self.card.as_deref().and_then(Rgb::from_hex),
            border: self.border.as_deref().and_then(Rgb::from_hex),
            foreground: Rgb::from_hex(&self.foreground).unwrap_or(fallback.foreground),
            primary: Rgb::from_hex(&self.primary).unwrap_or(fallback.primary),
            secondary: Rgb::from_hex(&self.secondary).unwrap_or(fallback.secondary),
        }
    }
}

/// Appearance settings scoped to one polarity (`Dark` or `Light`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeThemeConfig {
    /// Active preset ID (`"logo-700"`, `"goosky"`, or `"custom"`).
    #[serde(default = "default_preset")]
    pub preset: String,
    /// Custom `#rrggbb` seed colors used when `preset == "custom"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeds: Option<SerializedSeeds>,
}

fn default_preset() -> String {
    theme::DEFAULT_PRESET_ID.to_owned()
}

impl Default for ModeThemeConfig {
    fn default() -> Self {
        Self {
            preset: default_preset(),
            seeds: None,
        }
    }
}

impl ModeThemeConfig {
    pub fn for_preset(preset_id: &str) -> Self {
        Self {
            preset: theme::normalize_preset_id(preset_id).to_owned(),
            seeds: None,
        }
    }

    pub fn is_custom(&self) -> bool {
        theme::normalize_preset_id(&self.preset) == theme::PRESET_CUSTOM
    }

    pub fn is_default(&self) -> bool {
        theme::normalize_preset_id(&self.preset) == theme::DEFAULT_PRESET_ID && self.seeds.is_none()
    }

    /// Resolve effective [`ThemeSeeds`] for `mode`, falling back to built-in defaults.
    pub fn resolved_seeds(&self, mode: ThemeMode) -> ThemeSeeds {
        let canonical = theme::normalize_preset_id(&self.preset);
        let fallback = theme::preset_seeds(theme::DEFAULT_PRESET_ID, mode);
        if canonical == theme::PRESET_CUSTOM {
            if let Some(custom) = &self.seeds {
                return custom.resolve_with_fallback(fallback);
            }
            return fallback;
        }
        theme::preset_seeds(canonical, mode)
    }

    /// Normalize preset ID and hex seed formatting in place.
    pub fn normalize(&mut self, mode: ThemeMode) {
        let canonical = theme::normalize_preset_id(&self.preset);
        if canonical == theme::PRESET_CUSTOM {
            if let Some(raw) = &self.seeds {
                let resolved = raw.resolve_with_fallback(theme::preset_seeds(
                    theme::DEFAULT_PRESET_ID,
                    mode,
                ));
                self.preset = theme::PRESET_CUSTOM.to_owned();
                self.seeds = Some(SerializedSeeds::from_theme_seeds(resolved));
            } else {
                self.preset = theme::DEFAULT_PRESET_ID.to_owned();
                self.seeds = None;
            }
        } else {
            self.preset = canonical.to_owned();
            self.seeds = None;
        }
    }
}

/// Top-level persisted appearance preferences (`[appearance]` in `config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    /// Preferred mode (`system`, `light`, or `dark`).
    #[serde(default)]
    pub mode: AppearanceMode,
    /// Preferred UI typeface family (`inter`, `system`, `mono`, `system-mono`, `serif`).
    #[serde(default)]
    pub font: FontFamily,
    /// Preferred UI font size scale (`small`, `default`, `large`, `xl`).
    #[serde(default)]
    pub font_size: FontSize,
    /// Preset & custom seeds used when rendering in Dark mode.
    #[serde(default)]
    pub dark: ModeThemeConfig,
    /// Preset & custom seeds used when rendering in Light mode.
    #[serde(default)]
    pub light: ModeThemeConfig,
}

impl AppearanceConfig {
    pub fn for_mode(&self, mode: ThemeMode) -> &ModeThemeConfig {
        match mode {
            ThemeMode::Dark => &self.dark,
            ThemeMode::Light => &self.light,
        }
    }

    pub fn for_mode_mut(&mut self, mode: ThemeMode) -> &mut ModeThemeConfig {
        match mode {
            ThemeMode::Dark => &mut self.dark,
            ThemeMode::Light => &mut self.light,
        }
    }

    pub fn resolved_seeds(&self, mode: ThemeMode) -> ThemeSeeds {
        self.for_mode(mode).resolved_seeds(mode)
    }

    pub fn typography(&self) -> Typography {
        Typography::new(self.font, self.font_size)
    }

    pub fn palette(&self, system_dark: bool) -> Palette {
        let resolved_mode = self.mode.resolve(system_dark);
        let seeds = self.resolved_seeds(resolved_mode);
        ThemeSpec::new(resolved_mode, seeds)
            .to_palette()
            .with_typography(self.typography())
    }

    pub fn normalize(&mut self) {
        self.dark.normalize(ThemeMode::Dark);
        self.light.normalize(ThemeMode::Light);
    }

    /// Migrate a legacy `theme = "<id>"` config field into `[appearance]`.
    pub fn from_legacy_theme_id(legacy_id: &str) -> Self {
        let (mode, preset) = theme::parse_legacy_theme_id(legacy_id);
        let app_mode = match mode {
            ThemeMode::Dark => AppearanceMode::Dark,
            ThemeMode::Light => AppearanceMode::Light,
        };
        Self {
            mode: app_mode,
            font: FontFamily::default(),
            font_size: FontSize::default(),
            dark: ModeThemeConfig::for_preset(preset),
            light: ModeThemeConfig::for_preset(preset),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Resolved runtime directory holding `config.toml`, the default db, and `imports/`.
    #[serde(skip)]
    pub data_dir: PathBuf,
    /// Local SQLite database the desktop reads and owns (schema migrations run at
    /// startup). Defaults to `<data_dir>/helilog.db`.
    #[serde(default)]
    pub db_path: PathBuf,
    /// Appearance preferences (mode, per-mode preset, and custom color seeds).
    #[serde(default)]
    pub appearance: AppearanceConfig,
}

/// Raw deserialization envelope supporting one-way migration from legacy `theme = "..."`.
#[derive(Debug, Deserialize)]
struct RawConfig {
    #[serde(default)]
    db_path: PathBuf,
    #[serde(default)]
    appearance: Option<AppearanceConfig>,
    #[serde(default)]
    theme: Option<String>,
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
            appearance: AppearanceConfig::default(),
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
        let raw = fs::read_to_string(config_path)
            .ok()
            .and_then(|contents| toml::from_str::<RawConfig>(&contents).ok());

        let Some(raw) = raw else {
            return defaults;
        };

        let db_path = if raw.db_path.as_os_str().is_empty() {
            data_dir.join("helilog.db")
        } else {
            raw.db_path
        };

        let mut appearance = if let Some(app) = raw.appearance {
            app
        } else if let Some(legacy_theme) = raw.theme {
            AppearanceConfig::from_legacy_theme_id(&legacy_theme)
        } else {
            AppearanceConfig::default()
        };
        appearance.normalize();

        Self {
            data_dir,
            db_path,
            appearance,
        }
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

/// Stable cross-platform identifier for [`rune::single_instance`], scoped to `data_dir`.
///
/// - For the default OS data directory, returns [`APP_ID`] (`"com.helilog.app"`), matching
///   the desktop app ID and Linux D-Bus `org.freedesktop.Application` bus name.
/// - For custom `HELILOG_DATA_DIR` overrides (dev runs, tests, isolated profiles), appends a
///   deterministic 64-bit hash segment (`com.helilog.app.d<16-hex>`) so isolated instances
///   never collide with the user's primary HeliLog window while duplicate launches sharing the
///   same custom `data_dir` still focus the existing window.
pub fn single_instance_id(data_dir: &Path) -> String {
    single_instance_id_with_default(data_dir, &default_data_dir())
}

fn single_instance_id_with_default(data_dir: &Path, default_dir: &Path) -> String {
    let normalized = normalize_path_for_identity(data_dir);
    let normalized_default = normalize_path_for_identity(default_dir);
    if paths_match_for_identity(&normalized, &normalized_default) {
        return APP_ID.to_owned();
    }
    let key = path_identity_bytes(&normalized);
    let hash = fnv1a_64(&key);
    // Prefix with `d` so the segment starts with an ASCII letter (valid D-Bus bus name)
    // and stays compact for Unix `sockaddr_un` socket paths (103 B on macOS, 107 B on Linux).
    format!("{APP_ID}.d{hash:016x}")
}

/// Best-effort canonicalization that yields the same path before and after a leaf directory
/// is created (e.g. resolving macOS `/tmp` -> `/private/tmp` on the deepest existing ancestor)
/// while collapsing redundant `.` / trailing separators.
fn normalize_path_for_identity(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = Some(path);
    while let Some(current) = cursor {
        if let Ok(canon) = fs::canonicalize(current) {
            let mut out = canon;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        if let Some(name) = current.file_name() {
            tail.push(name.to_os_string());
            cursor = current.parent().filter(|p| !p.as_os_str().is_empty());
        } else {
            break;
        }
    }

    // Relative path whose leading directory does not exist yet: anchor against cwd if available.
    if path.is_relative()
        && let Ok(cwd) = std::env::current_dir()
        && let Ok(canon_cwd) = fs::canonicalize(cwd)
    {
        return push_clean_components(canon_cwd, path);
    }

    push_clean_components(PathBuf::new(), path)
}

fn push_clean_components(mut base: PathBuf, path: &Path) -> PathBuf {
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                base.pop();
            }
            other => base.push(other.as_os_str()),
        }
    }
    base
}

fn paths_match_for_identity(a: &Path, b: &Path) -> bool {
    path_identity_bytes(a) == path_identity_bytes(b)
}

fn path_identity_bytes(path: &Path) -> Vec<u8> {
    let raw = path.as_os_str().as_encoded_bytes();
    if cfg!(windows) {
        raw.iter().map(u8::to_ascii_lowercase).collect()
    } else {
        raw.to_vec()
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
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
        assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);
        assert_eq!(cfg.appearance.dark.preset, theme::PRESET_LOGO_700);
        assert_eq!(cfg.appearance.light.preset, theme::PRESET_LOGO_700);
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
        assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);
        assert_eq!(cfg.appearance.dark.preset, theme::PRESET_LOGO_700);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_migrates_legacy_theme_field() {
        let dir = std::env::temp_dir().join(format!(
            "helilog-cfg-legacy-theme-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        fs::write(dir.join("config.toml"), "theme = \"goosky-light\"\n").expect("write legacy");
        let cfg = Config::load_from(dir.clone());
        assert_eq!(cfg.appearance.mode, AppearanceMode::Light);
        assert_eq!(cfg.appearance.dark.preset, theme::PRESET_GOOSKY);
        assert_eq!(cfg.appearance.light.preset, theme::PRESET_GOOSKY);
        assert_eq!(cfg.db_path, dir.join("helilog.db"));

        fs::write(dir.join("config.toml"), "theme = \"goosky-dark\"\n").expect("write legacy");
        let dark_cfg = Config::load_from(dir.clone());
        assert_eq!(dark_cfg.appearance.mode, AppearanceMode::Dark);
        assert_eq!(dark_cfg.appearance.dark.preset, theme::PRESET_GOOSKY);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_reload_persists_appearance_and_custom_seeds() {
        let dir = std::env::temp_dir().join(format!(
            "helilog-cfg-appearance-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let custom_dark = ThemeSeeds::new(
            Rgb::new(0x10, 0x14, 0x20),
            Rgb::new(0xe8, 0xee, 0xff),
            Rgb::new(0x38, 0xbd, 0xf8),
            Rgb::new(0xf4, 0x72, 0xb6),
        )
        .with_card(Some(Rgb::new(0x1b, 0x22, 0x34)))
        .with_border(Some(Rgb::new(0x36, 0x41, 0x5c)));

        let mut cfg = Config::for_data_dir(dir.clone());
        cfg.appearance.mode = AppearanceMode::System;
        cfg.appearance.font = FontFamily::Mono;
        cfg.appearance.font_size = FontSize::Large;
        cfg.appearance.dark = ModeThemeConfig {
            preset: theme::PRESET_CUSTOM.to_owned(),
            seeds: Some(SerializedSeeds::from_theme_seeds(custom_dark)),
        };
        cfg.appearance.light = ModeThemeConfig::for_preset(theme::PRESET_GOOSKY);
        cfg.save().expect("save config");

        let reloaded = Config::load_from(dir.clone());
        assert_eq!(reloaded.appearance.mode, AppearanceMode::System);
        assert_eq!(reloaded.appearance.font, FontFamily::Mono);
        assert_eq!(reloaded.appearance.font_size, FontSize::Large);
        assert_eq!(reloaded.appearance.dark.preset, theme::PRESET_CUSTOM);
        assert_eq!(reloaded.appearance.resolved_seeds(ThemeMode::Dark), custom_dark);
        assert_eq!(reloaded.appearance.light.preset, theme::PRESET_GOOSKY);
        assert_eq!(reloaded.db_path, dir.join("helilog.db"));

        // Invalid custom hex falls back per-field without dropping valid custom seeds.
        fs::write(
            dir.join("config.toml"),
            "[appearance]\nmode = \"dark\"\n[appearance.dark]\npreset = \"custom\"\n[appearance.dark.seeds]\nbackground = \"not-hex\"\nforeground = \"#fafafa\"\nprimary = \"#ff0088\"\nsecondary = \"#00d4ff\"\n",
        )
        .expect("write partial invalid hex");
        let sanitized = Config::load_from(dir.clone());
        let resolved = sanitized.appearance.resolved_seeds(ThemeMode::Dark);
        assert_eq!(
            resolved.background,
            theme::preset_seeds(theme::DEFAULT_PRESET_ID, ThemeMode::Dark).background
        );
        assert_eq!(resolved.foreground, Rgb::new(0xfa, 0xfa, 0xfa));
        assert_eq!(resolved.primary, Rgb::new(0xff, 0x00, 0x88));
        assert_eq!(resolved.secondary, Rgb::new(0x00, 0xd4, 0xff));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_instance_id_uses_app_id_for_default_dir_and_stable_hash_for_custom_dirs() {
        let root = std::env::temp_dir().join(format!(
            "helilog-single-instance-id-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test root");

        let default_dir = root.join("default-profile");
        let default_with_dot = default_dir.join(".");
        assert_eq!(
            single_instance_id_with_default(&default_dir, &default_dir),
            APP_ID
        );
        assert_eq!(
            single_instance_id_with_default(&default_with_dot, &default_dir),
            APP_ID
        );

        // Custom data_dir produces a deterministic, compact, D-Bus-valid suffix that stays
        // identical before and after the directory is created on disk.
        let custom_a = root.join("profile-a");
        let custom_b = root.join("profile-b");
        let id_before_create = single_instance_id_with_default(&custom_a, &default_dir);
        fs::create_dir_all(&custom_a).expect("create custom_a");
        let id_after_create = single_instance_id_with_default(&custom_a, &default_dir);

        assert_eq!(id_before_create, id_after_create);
        assert!(id_after_create.starts_with(&format!("{APP_ID}.d")));
        assert_eq!(id_after_create.len(), APP_ID.len() + 2 + 16);
        assert!(
            id_after_create
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.')
        );
        assert_ne!(
            id_after_create,
            single_instance_id_with_default(&custom_b, &default_dir)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
