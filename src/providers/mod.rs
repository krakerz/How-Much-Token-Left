//! Provider trait, shared screen-parsing helpers, and parallel probe runner.

pub mod agy;
pub mod claude;
pub mod cleanup;
pub mod codex;
pub mod gemini;
pub mod opencode;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use regex::Regex;

use crate::model::{ProviderId, QuotaReport, QuotaSnapshot, QuotaWindow};
use crate::providers::cleanup::SessionSnapshot;
use crate::pty_probe::{self, PtyCommand};

static PCT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*%\s*(used|left|remaining)")
        .expect("percentage regex must compile")
});

static RESET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bresets?\b.*").expect("reset regex must compile"));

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

    /// Locates the provider binary on `PATH`, if installed.
    fn detect(&self) -> Option<PathBuf> {
        which::which(self.binary_name()).ok()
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
        let cmd = self.build_command(binary);
        let probe_res =
            pty_probe::run_pty_probe(&cmd, sandbox, timeout, |lines| self.is_complete(lines));
        let _ = snapshot.cleanup_new();

        match probe_res {
            Err(err) => QuotaReport {
                provider: self.id(),
                installed: true,
                windows: Vec::new(),
                fetched_at: Utc::now(),
                error: Some(format!("{err:#}")),
            },
            Ok(res) => match self.parse_screen(&res.screen_lines) {
                Ok(windows) => QuotaReport {
                    provider: self.id(),
                    installed: true,
                    windows,
                    fetched_at: Utc::now(),
                    error: None,
                },
                Err(parse_err) => {
                    let error = if res.timed_out {
                        format!("timed out after {}s: {parse_err}", timeout.as_secs())
                    } else {
                        parse_err
                    };
                    QuotaReport {
                        provider: self.id(),
                        installed: true,
                        windows: Vec::new(),
                        fetched_at: Utc::now(),
                        error: Some(error),
                    }
                }
            },
        }
    }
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

/// Returns the user's home directory from `$HOME`, if set and non-empty.
pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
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

/// Extracts the reset description starting at `Reset` / `Resets` / `resets`, if present.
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
