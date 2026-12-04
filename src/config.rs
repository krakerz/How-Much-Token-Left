//! Configuration loading, clamping, and atomic persistence.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::ProviderId;

/// Minimum allowed refresh interval in seconds.
pub const MIN_REFRESH_SECONDS: u64 = 60;
/// Default refresh interval in seconds.
pub const DEFAULT_REFRESH_SECONDS: u64 = 300;
/// Minimum allowed provider query timeout in seconds.
pub const MIN_TIMEOUT_SECONDS: u64 = 5;
/// Default provider query timeout in seconds.
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 20;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// UI theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    #[default]
    System,
}

fn default_minimize_to_tray() -> bool {
    true
}

fn default_check_updates() -> bool {
    true
}

fn default_notify_weekly_reset() -> bool {
    true
}

/// Application configuration persisted as TOML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub refresh_seconds: u64,
    pub timeout_seconds: u64,
    pub enabled_providers: Vec<ProviderId>,
    pub theme: Theme,
    pub compact_mode: bool,
    #[serde(default = "default_minimize_to_tray")]
    pub minimize_to_tray: bool,
    #[serde(default = "default_check_updates")]
    pub check_updates: bool,
    #[serde(default = "default_notify_weekly_reset")]
    pub notify_weekly_reset: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            refresh_seconds: DEFAULT_REFRESH_SECONDS,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
            enabled_providers: ProviderId::ALL.to_vec(),
            theme: Theme::System,
            compact_mode: false,
            minimize_to_tray: true,
            check_updates: true,
            notify_weekly_reset: true,
        }
    }
}

fn non_empty_os(val: Option<&OsStr>) -> Option<PathBuf> {
    val.filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn resolve_home_dir(
    userprofile: Option<&OsStr>,
    home: Option<&OsStr>,
    homedrive: Option<&OsStr>,
    homepath: Option<&OsStr>,
    is_windows: bool,
) -> Option<PathBuf> {
    if is_windows {
        if let Some(dir) = non_empty_os(userprofile) {
            return Some(dir);
        }
        if let Some(dir) = non_empty_os(home) {
            return Some(dir);
        }
        if let (Some(drive), Some(path)) = (
            homedrive.filter(|v| !v.is_empty()),
            homepath.filter(|v| !v.is_empty()),
        ) {
            let mut combined = drive.to_os_string();
            combined.push(path);
            return Some(PathBuf::from(combined));
        }
        None
    } else {
        non_empty_os(home)
    }
}

fn resolve_config_base_dir(
    appdata: Option<&OsStr>,
    userprofile: Option<&OsStr>,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    is_windows: bool,
) -> Option<PathBuf> {
    if is_windows {
        if let Some(dir) = non_empty_os(appdata) {
            return Some(dir);
        }
        if let Some(profile) = non_empty_os(userprofile) {
            return Some(profile.join("AppData").join("Roaming"));
        }
    }
    if let Some(dir) = non_empty_os(xdg_config_home) {
        return Some(dir);
    }
    non_empty_os(home).map(|h| h.join(".config"))
}

fn resolve_cache_base_dir(
    localappdata: Option<&OsStr>,
    userprofile: Option<&OsStr>,
    xdg_cache_home: Option<&OsStr>,
    home: Option<&OsStr>,
    is_windows: bool,
) -> Option<PathBuf> {
    if is_windows {
        if let Some(dir) = non_empty_os(localappdata) {
            return Some(dir);
        }
        if let Some(profile) = non_empty_os(userprofile) {
            return Some(profile.join("AppData").join("Local"));
        }
    }
    if let Some(dir) = non_empty_os(xdg_cache_home) {
        return Some(dir);
    }
    non_empty_os(home).map(|h| h.join(".cache"))
}

/// Returns the user's home directory using platform-appropriate environment variables.
pub(crate) fn home_dir() -> Option<PathBuf> {
    resolve_home_dir(
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("HOMEDRIVE").as_deref(),
        std::env::var_os("HOMEPATH").as_deref(),
        cfg!(target_os = "windows"),
    )
}

/// Returns the platform base directory for application configuration.
///
/// # Errors
///
/// Returns an error if no platform config or home environment variable is set.
pub(crate) fn config_base_dir() -> Result<PathBuf> {
    resolve_config_base_dir(
        std::env::var_os("APPDATA").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        cfg!(target_os = "windows"),
    )
    .context("cannot determine config directory: no APPDATA, XDG_CONFIG_HOME, or HOME set")
}

/// Returns the platform base directory for application cache files.
///
/// # Errors
///
/// Returns an error if no platform cache or home environment variable is set.
pub(crate) fn cache_base_dir() -> Result<PathBuf> {
    resolve_cache_base_dir(
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
        std::env::var_os("XDG_CACHE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        cfg!(target_os = "windows"),
    )
    .context("cannot determine cache directory: no LOCALAPPDATA, XDG_CACHE_HOME, or HOME set")
}

/// Returns the default configuration file path (`%APPDATA%\hmtl\config.toml` on
/// Windows, `$XDG_CONFIG_HOME/hmtl/config.toml` or `$HOME/.config/hmtl/config.toml`
/// on Unix).
///
/// # Errors
///
/// Returns an error if no platform config or home environment variable is set.
pub fn default_config_path() -> Result<PathBuf> {
    Ok(config_base_dir()?.join("hmtl").join("config.toml"))
}

impl Config {
    /// Loads configuration from `path`, returning [`Config::default()`] when missing.
    ///
    /// Clamps `refresh_seconds` to at least [`MIN_REFRESH_SECONDS`] and
    /// `timeout_seconds` to at least [`MIN_TIMEOUT_SECONDS`].
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or contains invalid TOML.
    pub fn load(path: &Path) -> Result<Self> {
        let contents = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => {
                return Err(err).with_context(|| format!("reading config {}", path.display()));
            }
        };

        let mut cfg: Self = toml::from_str(&contents)
            .with_context(|| format!("parsing config {}", path.display()))?;
        cfg.refresh_seconds = cfg.refresh_seconds.max(MIN_REFRESH_SECONDS);
        cfg.timeout_seconds = cfg.timeout_seconds.max(MIN_TIMEOUT_SECONDS);
        Ok(cfg)
    }

    /// Saves the configuration atomically to `path`, creating parent directories.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization, directory creation, or atomic write fails.
    pub fn save(&self, path: &Path) -> Result<()> {
        let serialized = toml::to_string_pretty(self).context("serializing config to TOML")?;
        atomic_write(path, serialized.as_bytes())
    }
}

/// Writes `bytes` to `path` via a unique temporary file in the same directory,
/// syncing to disk before renaming.
///
/// # Errors
///
/// Returns an error if parent directory creation, temp file creation, writing,
/// syncing, or renaming fails.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("creating parent directory {}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("hmtl.tmp");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = parent.join(tmp_name);

    let write_result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("creating temp file {}", tmp_path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("writing temp file {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("syncing temp file {}", tmp_path.display()))?;
        drop(file);
        fs::rename(&tmp_path, path)
            .with_context(|| format!("renaming {} to {}", tmp_path.display(), path.display()))?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn missing_file_returns_default() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("missing.toml");
        let cfg = Config::load(&path).expect("missing file should yield default");
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "compact_mode = true\ntheme = \"dark\"\n").unwrap();

        let cfg = Config::load(&path).expect("partial config should load");
        assert_eq!(cfg.refresh_seconds, DEFAULT_REFRESH_SECONDS);
        assert_eq!(cfg.timeout_seconds, DEFAULT_TIMEOUT_SECONDS);
        assert_eq!(cfg.enabled_providers, ProviderId::ALL);
        assert_eq!(cfg.theme, Theme::Dark);
        assert!(cfg.compact_mode);
        assert!(cfg.minimize_to_tray);
        assert!(cfg.check_updates);
        assert!(cfg.notify_weekly_reset);
    }

    #[test]
    fn load_clamps_minimum_values() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "refresh_seconds = 10\ntimeout_seconds = 1\n").unwrap();

        let cfg = Config::load(&path).expect("clamped config should load");
        assert_eq!(cfg.refresh_seconds, MIN_REFRESH_SECONDS);
        assert_eq!(cfg.timeout_seconds, MIN_TIMEOUT_SECONDS);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        let cfg = Config {
            refresh_seconds: 120,
            timeout_seconds: 15,
            enabled_providers: vec![ProviderId::Claude, ProviderId::Codex],
            theme: Theme::Light,
            compact_mode: true,
            minimize_to_tray: false,
            check_updates: false,
            notify_weekly_reset: false,
        };

        cfg.save(&path).expect("save should succeed");
        let loaded = Config::load(&path).expect("load should succeed");
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn invalid_toml_returns_error() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("bad.toml");
        fs::write(&path, "refresh_seconds = [not a number").unwrap();

        assert!(Config::load(&path).is_err());
    }

    #[test]
    fn resolve_home_dir_windows_and_unix() {
        assert_eq!(
            resolve_home_dir(
                Some(OsStr::new("C:\\Users\\alice")),
                Some(OsStr::new("/home/alice")),
                Some(OsStr::new("C:")),
                Some(OsStr::new("\\Users\\bob")),
                true,
            ),
            Some(PathBuf::from("C:\\Users\\alice"))
        );
        assert_eq!(
            resolve_home_dir(
                Some(OsStr::new("")),
                Some(OsStr::new("C:\\msys64\\home\\alice")),
                None,
                None,
                true,
            ),
            Some(PathBuf::from("C:\\msys64\\home\\alice"))
        );
        assert_eq!(
            resolve_home_dir(
                None,
                None,
                Some(OsStr::new("D:")),
                Some(OsStr::new("\\Users\\alice")),
                true,
            ),
            Some(PathBuf::from("D:\\Users\\alice"))
        );
        assert_eq!(
            resolve_home_dir(
                Some(OsStr::new("C:\\Users\\alice")),
                Some(OsStr::new("/home/alice")),
                None,
                None,
                false,
            ),
            Some(PathBuf::from("/home/alice"))
        );
    }

    #[test]
    fn resolve_config_and_cache_base_dirs_windows_and_unix() {
        assert_eq!(
            resolve_config_base_dir(
                Some(OsStr::new("C:\\Users\\alice\\AppData\\Roaming")),
                Some(OsStr::new("C:\\Users\\alice")),
                None,
                None,
                true,
            ),
            Some(PathBuf::from("C:\\Users\\alice\\AppData\\Roaming"))
        );
        assert_eq!(
            resolve_config_base_dir(None, Some(OsStr::new("C:\\Users\\alice")), None, None, true,),
            Some(
                PathBuf::from("C:\\Users\\alice")
                    .join("AppData")
                    .join("Roaming")
            )
        );
        assert_eq!(
            resolve_config_base_dir(
                None,
                None,
                Some(OsStr::new("/xdg/cfg")),
                Some(OsStr::new("/home/alice")),
                false,
            ),
            Some(PathBuf::from("/xdg/cfg"))
        );

        assert_eq!(
            resolve_cache_base_dir(
                Some(OsStr::new("C:\\Users\\alice\\AppData\\Local")),
                Some(OsStr::new("C:\\Users\\alice")),
                None,
                None,
                true,
            ),
            Some(PathBuf::from("C:\\Users\\alice\\AppData\\Local"))
        );
        assert_eq!(
            resolve_cache_base_dir(None, Some(OsStr::new("C:\\Users\\alice")), None, None, true,),
            Some(
                PathBuf::from("C:\\Users\\alice")
                    .join("AppData")
                    .join("Local")
            )
        );
        assert_eq!(
            resolve_cache_base_dir(None, None, None, Some(OsStr::new("/home/alice")), false),
            Some(PathBuf::from("/home/alice/.cache"))
        );
    }
}
