//! Configuration loading, clamping, and atomic persistence.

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
        }
    }
}

/// Returns the default configuration file path (`$XDG_CONFIG_HOME/hmtl/config.toml`
/// or `$HOME/.config/hmtl/config.toml`).
///
/// # Errors
///
/// Returns an error if neither `XDG_CONFIG_HOME` nor `HOME` is set.
pub fn default_config_path() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => {
            let home = std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .context("neither XDG_CONFIG_HOME nor HOME is set")?;
            PathBuf::from(home).join(".config")
        }
    };
    Ok(base.join("hmtl").join("config.toml"))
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
}
