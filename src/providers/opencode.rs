//! OpenCode (`/usage`) provider implementation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;

use crate::model::{ProviderId, QuotaReport, QuotaWindow};
use crate::providers::{
    Provider, build_window, extract_inline_label, find_nearby_reset, home_dir, parse_pct_line,
};
use crate::pty_probe::PtyCommand;

/// Provider adapter for the `opencode` CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpencodeProvider;

impl Provider for OpencodeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Opencode
    }

    fn binary_name(&self) -> &'static str {
        "opencode"
    }

    fn session_dirs(&self, _sandbox: &Path) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(home) = home_dir() {
            dirs.push(
                home.join(".local")
                    .join("share")
                    .join("opencode")
                    .join("storage"),
            );
        }
        #[cfg(target_os = "windows")]
        if let Ok(local) = crate::config::cache_base_dir() {
            dirs.push(local.join("opencode").join("storage"));
        }
        dirs
    }

    fn build_command(&self, binary: PathBuf) -> PtyCommand {
        PtyCommand {
            program: binary,
            args: Vec::new(),
            env_remove: Vec::new(),
            env_set: Vec::new(),
            trigger_command: "/usage\r".to_owned(),
            exit_sequences: vec![
                "\x1b".to_owned(),
                "/exit\r".to_owned(),
                "\x03".to_owned(),
                "\x04".to_owned(),
            ],
            settle_delay: Duration::from_millis(800),
            ready_markers: vec!["OpenCode".to_owned(), "opencode".to_owned(), ">".to_owned()],
            auto_confirm: None,
        }
    }

    fn probe(&self, _sandbox: &Path, _timeout: Duration) -> QuotaReport {
        if self.detect().is_none() {
            return QuotaReport {
                provider: self.id(),
                installed: false,
                windows: Vec::new(),
                fetched_at: Utc::now(),
                error: None,
            };
        }

        QuotaReport {
            provider: self.id(),
            installed: true,
            windows: Vec::new(),
            fetched_at: Utc::now(),
            error: Some("no plan quota % (OpenCode reports local stats only)".to_owned()),
        }
    }

    fn parse_screen(&self, lines: &[String]) -> Result<Vec<QuotaWindow>, String> {
        let mut windows = Vec::new();
        let mut pending_label: Option<String> = None;

        for (idx, raw) in lines.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some((pct, kind)) = parse_pct_line(trimmed) {
                let label = extract_inline_label(trimmed)
                    .or_else(|| pending_label.take())
                    .unwrap_or_else(|| "usage".to_owned());
                let reset_text = find_nearby_reset(lines, idx, 2);
                windows.push(build_window(label, pct, kind, reset_text));
                pending_label = None;
                continue;
            }

            if looks_like_heading(trimmed) {
                pending_label = Some(trimmed.trim_end_matches(':').to_owned());
            }
        }

        if windows.is_empty() {
            if let Some(err_line) = detect_error(lines) {
                return Err(err_line);
            }
            return Err("no OpenCode usage data found on screen".to_owned());
        }

        Ok(windows)
    }
}

fn looks_like_heading(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    !lower.starts_with("reset")
        && !lower.starts_with("error")
        && !line.starts_with('>')
        && (lower.contains("usage")
            || lower.contains("quota")
            || lower.contains("session")
            || lower.contains("weekly")
            || lower.contains("monthly")
            || lower.contains("daily"))
}

fn detect_error(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("not configured")
            || lower.contains("unauthorized")
            || lower.contains("usage unavailable")
            || lower.starts_with("error:")
        {
            Some(trimmed.to_owned())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty_probe::extract_screen_lines;

    fn render(bytes: &[u8]) -> Vec<String> {
        let mut parser = vt100::Parser::new(40, 120, 0);
        parser.process(bytes);
        extract_screen_lines(parser.screen())
    }

    #[test]
    fn parses_multi_window_usage_screen() {
        let screen = render(
            b"\x1b[1mOpenCode Usage\x1b[0m\r\n\
              Session quota: 18% used\r\n\
              Resets in 1h 30m\r\n\
              Monthly quota: 64% remaining\r\n\
              Resets on Dec 1\r\n",
        );

        let windows = OpencodeProvider
            .parse_screen(&screen)
            .expect("should parse opencode usage");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Session quota");
        assert_eq!(windows[0].used_pct, 18.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("Resets in 1h 30m"));
        assert_eq!(windows[1].label, "Monthly quota");
        assert_eq!(windows[1].remaining_pct, 64.0);
        assert_eq!(windows[1].used_pct, 36.0);
    }

    #[test]
    fn returns_error_on_error_screen() {
        let screen = render(b"\x1b[31mError: Provider quota not configured\x1b[0m\r\n");
        let err = OpencodeProvider
            .parse_screen(&screen)
            .expect_err("error screen should fail");
        assert!(err.contains("not configured"));
    }

    #[test]
    fn returns_error_on_incomplete_screen() {
        let screen = render(b"OpenCode\r\n> \r\n");
        assert!(OpencodeProvider.parse_screen(&screen).is_err());
    }
}
