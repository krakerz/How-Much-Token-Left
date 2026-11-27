//! JSON cache persistence and freshness checks for [`QuotaSnapshot`].

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use crate::config::atomic_write;
use crate::model::QuotaSnapshot;

/// Returns the default cache file path (`$XDG_CACHE_HOME/hmtl/cache.json`
/// or `$HOME/.cache/hmtl/cache.json`).
///
/// # Errors
///
/// Returns an error if neither `XDG_CACHE_HOME` nor `HOME` is set.
pub fn default_cache_path() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => {
            let home = std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .context("neither XDG_CACHE_HOME nor HOME is set")?;
            PathBuf::from(home).join(".cache")
        }
    };
    Ok(base.join("hmtl").join("cache.json"))
}

/// Loads a cached [`QuotaSnapshot`] from `path`, returning `Ok(None)` if missing.
///
/// # Errors
///
/// Returns an error if reading or JSON deserialization fails.
pub fn load(path: &Path) -> Result<Option<QuotaSnapshot>> {
    let contents = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("reading cache {}", path.display()));
        }
    };

    let snapshot = serde_json::from_str(&contents)
        .with_context(|| format!("parsing cache {}", path.display()))?;
    Ok(Some(snapshot))
}

/// Saves `snapshot` as pretty-printed JSON atomically to `path`.
///
/// # Errors
///
/// Returns an error if JSON serialization or atomic write fails.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by Phase 2 refresh flow and unit tests")
)]
#[must_use = "handle the save Result"]
pub fn save(path: &Path, snapshot: &QuotaSnapshot) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(snapshot).context("serializing snapshot cache")?;
    atomic_write(path, &bytes)
}

/// Returns `true` iff `0 <= (now - snapshot.generated_at).num_seconds() < max_age_secs as i64`.
#[must_use]
pub fn is_fresh(snapshot: &QuotaSnapshot, now: DateTime<Utc>, max_age_secs: u64) -> bool {
    let age = (now - snapshot.generated_at).num_seconds();
    let max_age = i64::try_from(max_age_secs).unwrap_or(i64::MAX);
    age >= 0 && age < max_age
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderId, QuotaReport, QuotaWindow};
    use chrono::{Duration, TimeZone};
    use tempfile::tempdir;

    fn sample_snapshot(generated_at: DateTime<Utc>) -> QuotaSnapshot {
        QuotaSnapshot {
            generated_at,
            reports: vec![QuotaReport {
                provider: ProviderId::Claude,
                installed: true,
                windows: vec![QuotaWindow::from_used("5h", 35.0, None, None)],
                fetched_at: generated_at,
                error: None,
            }],
        }
    }

    #[test]
    fn missing_cache_returns_none() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("missing.json");
        assert_eq!(load(&path).expect("missing cache is Ok(None)"), None);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("cache.json");
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        let snapshot = sample_snapshot(now);

        save(&path, &snapshot).expect("save cache");
        let loaded = load(&path).expect("load cache");
        assert_eq!(loaded, Some(snapshot));
    }

    #[test]
    fn freshness_boundaries() {
        let base = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        let snapshot = sample_snapshot(base);

        assert!(is_fresh(&snapshot, base, 60));
        assert!(is_fresh(&snapshot, base + Duration::seconds(59), 60));
        assert!(!is_fresh(&snapshot, base + Duration::seconds(60), 60));
        assert!(!is_fresh(&snapshot, base - Duration::seconds(1), 60));
        assert!(!is_fresh(&snapshot, base, 0));
    }
}
