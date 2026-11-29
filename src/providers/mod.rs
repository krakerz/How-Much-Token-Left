//! Provider trait, shared screen-parsing helpers, and parallel probe runner.

pub mod agy;
pub mod claude;
pub mod cleanup;
pub mod codex;
pub mod gemini;
pub mod opencode;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use regex::Regex;

use crate::model::{ProviderId, QuotaReport, QuotaSnapshot, QuotaWindow};
use crate::providers::cleanup::SessionSnapshot;
use crate::pty_probe::{self, PtyCommand};

static PCT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*%\s*(used|left|remaining)")
        .expect("percentage regex must compile")
});

static RESET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:resets?|refreshes)\b.*").expect("reset regex must compile")
});

static COMPACT_STATUS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(5h|wk|weekly|7d)\s+(\d+(?:\.\d+)?)\s*%(?:\s*\(([^)]+)\))?")
        .expect("compact statusline regex must compile")
});

/// Whether a parsed percentage represents consumed or remaining quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PctKind {
    Used,
    Remaining,
}

/// Interface implemented by each CLI coding agent provider.
pub trait Provider: Sync {
    /// Canonical provider identifier.
    fn id(&self) -> ProviderId;

    /// Executable name searched on `PATH`.
    fn binary_name(&self) -> &'static str;

    /// Locates the provider binary on `PATH` (or standard Windows install dirs), if installed.
    fn detect(&self) -> Option<PathBuf> {
        let name = self.binary_name();
        if let Ok(path) = which::which(name) {
            return Some(path);
        }
        #[cfg(target_os = "windows")]
        {
            let dirs = windows_candidate_dirs(name);
            resolve_windows_candidate(name, &dirs)
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Directories where the provider writes ephemeral session files.
    fn session_dirs(&self, sandbox: &Path) -> Vec<PathBuf>;

    /// Builds the PTY command specification for probing this provider.
    fn build_command(&self, binary: PathBuf) -> PtyCommand;

    /// Returns `true` when the rendered screen already contains parseable output.
    fn is_complete(&self, lines: &[String]) -> bool {
        self.parse_screen(lines).is_ok()
    }

    /// Parses rendered terminal screen lines into [`QuotaWindow`] entries.
    ///
    /// # Errors
    ///
    /// Returns a descriptive error string when the screen does not contain valid
    /// quota data or displays an error message.
    fn parse_screen(&self, lines: &[String]) -> std::result::Result<Vec<QuotaWindow>, String>;

    /// Runs the full probe lifecycle (detect, snapshot, PTY probe, cleanup, parse).
    fn probe(&self, sandbox: &Path, timeout: Duration) -> QuotaReport {
        let Some(binary) = self.detect() else {
            return QuotaReport {
                provider: self.id(),
                installed: false,
                windows: Vec::new(),
                fetched_at: Utc::now(),
                error: None,
            };
        };

        let snapshot = SessionSnapshot::capture(&self.session_dirs(sandbox));
        let cmd = self.build_command(binary.clone());
        let (wrapped_program, wrapped_args) =
            pty_probe::prepare_pty_program(&binary, &cmd.args, cfg!(target_os = "windows"));
        let probe_res =
            pty_probe::run_pty_probe(&cmd, sandbox, timeout, |lines| self.is_complete(lines));
        let _ = snapshot.cleanup_new();

        match probe_res {
            Err(err) => {
                let fetched_at = Utc::now();
                let error = format!("{err:#}");
                write_probe_debug_log(&ProbeDebugEntry {
                    timestamp: fetched_at,
                    provider: self.id(),
                    binary: &binary,
                    wrapped_program: &wrapped_program,
                    wrapped_args: &wrapped_args,
                    cwd: sandbox,
                    timed_out: false,
                    bytes_received: 0,
                    error: &error,
                    screen_lines: &[],
                });
                QuotaReport {
                    provider: self.id(),
                    installed: true,
                    windows: Vec::new(),
                    fetched_at,
                    error: Some(error),
                }
            }
            Ok(res) => match self.parse_screen(&res.screen_lines) {
                Ok(windows) => {
                    if let Ok(path) = probe_debug_log_path(self.id()) {
                        let _ = fs::remove_file(path);
                    }
                    QuotaReport {
                        provider: self.id(),
                        installed: true,
                        windows,
                        fetched_at: Utc::now(),
                        error: None,
                    }
                }
                Err(parse_err) => {
                    let fetched_at = Utc::now();
                    let error = if res.timed_out {
                        format!("timed out after {}s: {parse_err}", timeout.as_secs())
                    } else {
                        parse_err
                    };
                    write_probe_debug_log(&ProbeDebugEntry {
                        timestamp: fetched_at,
                        provider: self.id(),
                        binary: &binary,
                        wrapped_program: &wrapped_program,
                        wrapped_args: &wrapped_args,
                        cwd: sandbox,
                        timed_out: res.timed_out,
                        bytes_received: res.bytes_received,
                        error: &error,
                        screen_lines: &res.screen_lines,
                    });
                    QuotaReport {
                        provider: self.id(),
                        installed: true,
                        windows: Vec::new(),
                        fetched_at,
                        error: Some(error),
                    }
                }
            },
        }
    }
}

/// Returns the diagnostic log path for failed probes of `provider`
/// (`%LOCALAPPDATA%\hmtl\probe-debug-<provider>.log` on Windows,
/// `$XDG_CACHE_HOME/hmtl/probe-debug-<provider>.log` or
/// `$HOME/.cache/hmtl/probe-debug-<provider>.log` on Unix).
///
/// # Errors
///
/// Returns an error if no platform cache or home environment variable is set.
pub fn probe_debug_log_path(provider: ProviderId) -> Result<PathBuf> {
    Ok(crate::config::cache_base_dir()?
        .join("hmtl")
        .join(format!("probe-debug-{}.log", provider.as_str())))
}

struct ProbeDebugEntry<'a> {
    timestamp: DateTime<Utc>,
    provider: ProviderId,
    binary: &'a Path,
    wrapped_program: &'a Path,
    wrapped_args: &'a [String],
    cwd: &'a Path,
    timed_out: bool,
    bytes_received: usize,
    error: &'a str,
    screen_lines: &'a [String],
}

fn format_probe_debug_log(entry: &ProbeDebugEntry<'_>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "timestamp_utc: {}", entry.timestamp.to_rfc3339());
    let _ = writeln!(out, "provider: {}", entry.provider.as_str());
    let _ = writeln!(out, "binary: {}", entry.binary.display());
    let _ = writeln!(
        out,
        "wrapped_command: {} {:?}",
        entry.wrapped_program.display(),
        entry.wrapped_args
    );
    let _ = writeln!(out, "cwd: {}", entry.cwd.display());
    let _ = writeln!(out, "timed_out: {}", entry.timed_out);
    let _ = writeln!(out, "bytes_received: {}", entry.bytes_received);
    let _ = writeln!(out, "error: {}", entry.error);
    let _ = writeln!(out, "screen_lines:");
    for (idx, line) in entry.screen_lines.iter().enumerate() {
        if !line.trim().is_empty() {
            let _ = writeln!(out, "row {:02}: {line}", idx + 1);
        }
    }
    out
}

fn write_probe_debug_log(entry: &ProbeDebugEntry<'_>) {
    let Ok(path) = probe_debug_log_path(entry.provider) else {
        return;
    };
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let _ = fs::write(path, format_probe_debug_log(entry));
}

/// Probes all `enabled` providers in parallel and returns a [`QuotaSnapshot`]
/// preserving the order of `enabled`.
///
/// # Errors
///
/// Returns an error if creating the shared sandbox directory fails.
pub fn probe_all(enabled: &[ProviderId], timeout: Duration) -> Result<QuotaSnapshot> {
    let sandbox = pty_probe::sandbox_dir()?;
    let providers: Vec<Box<dyn Provider + Send>> =
        enabled.iter().copied().map(make_provider).collect();

    let reports = thread::scope(|scope| {
        let handles: Vec<_> = providers
            .iter()
            .map(|provider| {
                let sandbox_ref = &sandbox;
                scope.spawn(move || provider.probe(sandbox_ref, timeout))
            })
            .collect();

        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| panic!("provider probe thread panicked"))
            })
            .collect()
    });

    Ok(QuotaSnapshot {
        generated_at: Utc::now(),
        reports,
    })
}

fn make_provider(id: ProviderId) -> Box<dyn Provider + Send> {
    match id {
        ProviderId::Claude => Box::new(claude::ClaudeProvider),
        ProviderId::Agy => Box::new(agy::AgyProvider),
        ProviderId::Opencode => Box::new(opencode::OpencodeProvider),
        ProviderId::Codex => Box::new(codex::CodexProvider),
        ProviderId::Gemini => Box::new(gemini::GeminiProvider),
    }
}

/// Returns the user's home directory using platform-appropriate environment variables.
pub(crate) fn home_dir() -> Option<PathBuf> {
    crate::config::home_dir()
}

#[cfg(target_os = "windows")]
fn windows_candidate_dirs(name: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let userprofile = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if let Some(profile) = &userprofile {
        dirs.push(profile.join(".local").join("bin"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(profile) = &userprofile {
        dirs.push(profile.join(".bun").join("bin"));
    }
    if let Some(localappdata) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(localappdata).join("Programs").join(name));
    }
    if let Some(profile) = &userprofile {
        dirs.push(profile.join("scoop").join("shims"));
        dirs.push(profile.join(".cargo").join("bin"));
    }
    dirs
}

#[cfg_attr(
    not(any(target_os = "windows", test)),
    expect(
        dead_code,
        reason = "used by Windows provider binary detection and tests"
    )
)]
fn resolve_windows_candidate(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        for ext in ["exe", "cmd"] {
            let candidate = dir.join(format!("{name}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Extracts a percentage value and whether it represents used or remaining quota.
pub(crate) fn parse_pct_line(line: &str) -> Option<(f32, PctKind)> {
    let caps = PCT_RE.captures(line)?;
    let value: f32 = caps.get(1)?.as_str().parse().ok()?;
    let kind_str = caps.get(2)?.as_str();
    let kind = if kind_str.eq_ignore_ascii_case("used") {
        PctKind::Used
    } else {
        PctKind::Remaining
    };
    Some((value, kind))
}

/// Extracts a label appearing before the `<pct>% <used|left|remaining>` token on a line.
pub(crate) fn extract_inline_label(line: &str) -> Option<String> {
    let mat = PCT_RE.find(line)?;
    let trimmed = line[..mat.start()]
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '|'))
        .trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| !c.is_alphanumeric()) {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Extracts the reset description starting at `Reset` / `Resets` / `Refreshes`, if present.
pub(crate) fn extract_reset_text(line: &str) -> Option<String> {
    let mat = RESET_RE.find(line)?;
    let trimmed = mat.as_str().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Builds a [`QuotaWindow`] from a label, parsed percentage, and optional reset text.
pub(crate) fn build_window(
    label: impl Into<String>,
    pct: f32,
    kind: PctKind,
    reset_text: Option<String>,
) -> QuotaWindow {
    match kind {
        PctKind::Used => QuotaWindow::from_used(label, pct, reset_text, None),
        PctKind::Remaining => QuotaWindow::from_remaining(label, pct, reset_text, None),
    }
}

/// Parses compact statusline tokens such as `5h 37% (2h27m) · wk 52% (4d13h)`.
pub(crate) fn parse_compact_statusline(line: &str) -> Vec<QuotaWindow> {
    COMPACT_STATUS_RE
        .captures_iter(line)
        .filter_map(|caps| {
            let raw_label = caps.get(1)?.as_str();
            let label = if raw_label.eq_ignore_ascii_case("5h") {
                "5h"
            } else {
                "weekly"
            };
            let pct: f32 = caps.get(2)?.as_str().parse().ok()?;
            let reset_text = caps
                .get(3)
                .map(|m| m.as_str().trim().to_owned())
                .filter(|s| !s.is_empty());
            Some(QuotaWindow::from_used(label, pct, reset_text, None))
        })
        .collect()
}

/// Finds a reset string on the current line or within the next `lookahead` lines.
pub(crate) fn find_nearby_reset(lines: &[String], idx: usize, lookahead: usize) -> Option<String> {
    if let Some(reset) = extract_reset_text(&lines[idx]) {
        return Some(reset);
    }
    let end = (idx + 1 + lookahead).min(lines.len());
    for line in &lines[(idx + 1)..end] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if parse_pct_line(trimmed).is_some() {
            break;
        }
        if let Some(reset) = extract_reset_text(trimmed) {
            return Some(reset);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn resolve_windows_candidate_prefers_exe_over_cmd_and_skips_missing() {
        let dir1 = tempdir().unwrap();
        let dir2 = tempdir().unwrap();
        let dirs = vec![dir1.path().to_path_buf(), dir2.path().to_path_buf()];

        assert_eq!(resolve_windows_candidate("claude", &dirs), None);

        let cmd_in_dir1 = dir1.path().join("claude.cmd");
        let exe_in_dir2 = dir2.path().join("claude.exe");
        fs::write(&cmd_in_dir1, b"@echo off\n").unwrap();
        fs::write(&exe_in_dir2, b"mz").unwrap();
        // dir1 has priority over dir2, so cmd in dir1 wins when dir1 has no .exe.
        assert_eq!(
            resolve_windows_candidate("claude", &dirs),
            Some(cmd_in_dir1)
        );

        let exe_in_dir1 = dir1.path().join("claude.exe");
        fs::write(&exe_in_dir1, b"mz").unwrap();
        // Within dir1, .exe takes priority over .cmd.
        assert_eq!(
            resolve_windows_candidate("claude", &dirs),
            Some(exe_in_dir1)
        );
    }

    #[test]
    fn extract_reset_text_matches_resets_and_refreshes() {
        assert_eq!(
            extract_reset_text("Refreshes in 3d 21h 49m").as_deref(),
            Some("Refreshes in 3d 21h 49m")
        );
        assert_eq!(
            extract_reset_text("  Resets in 4h 12m  ").as_deref(),
            Some("Resets in 4h 12m")
        );
    }

    #[test]
    fn format_probe_debug_log_includes_metadata_and_numbered_screen_lines() {
        let timestamp = DateTime::parse_from_rfc3339("2026-11-29T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let wrapped_args = vec!["/C".to_owned(), "claude.cmd".to_owned()];
        let lines = vec![
            String::new(),
            "Welcome to Claude".to_owned(),
            "   ".to_owned(),
            "Error: not logged in".to_owned(),
        ];
        let rendered = format_probe_debug_log(&ProbeDebugEntry {
            timestamp,
            provider: ProviderId::Claude,
            binary: Path::new(r"C:\npm\claude.cmd"),
            wrapped_program: Path::new("cmd.exe"),
            wrapped_args: &wrapped_args,
            cwd: Path::new(r"C:\cache\hmtl\sandbox"),
            timed_out: true,
            bytes_received: 512,
            error: "timed out after 20s: missing quota",
            screen_lines: &lines,
        });

        assert!(rendered.contains("provider: claude"));
        assert!(rendered.contains(r"binary: C:\npm\claude.cmd"));
        assert!(rendered.contains("timed_out: true"));
        assert!(rendered.contains("bytes_received: 512"));
        assert!(rendered.contains("error: timed out after 20s: missing quota"));
        assert!(rendered.contains("row 02: Welcome to Claude"));
        assert!(rendered.contains("row 04: Error: not logged in"));
        assert!(!rendered.contains("row 01:"));
        assert!(!rendered.contains("row 03:"));
    }
}
