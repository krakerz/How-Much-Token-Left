//! OpenAI Codex (`/status`) provider implementation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::model::{ProviderId, QuotaWindow};
use crate::providers::{Provider, build_window, find_nearby_reset, home_dir, parse_pct_line};
use crate::pty_probe::PtyCommand;

/// Provider adapter for the `codex` CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodexProvider;

impl Provider for CodexProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn binary_name(&self) -> &'static str {
        "codex"
    }

    fn session_dirs(&self, _sandbox: &Path) -> Vec<PathBuf> {
        let Some(home) = home_dir() else {
            return Vec::new();
        };
        vec![home.join(".codex").join("sessions")]
    }

    fn build_command(&self, binary: PathBuf) -> PtyCommand {
        PtyCommand {
            program: binary,
            args: Vec::new(),
            env_remove: Vec::new(),
            env_set: Vec::new(),
            trigger_command: "/status\r".to_owned(),
            exit_sequences: vec![
                "\x1b".to_owned(),
                "/exit\r".to_owned(),
                "\x03".to_owned(),
                "\x04".to_owned(),
            ],
            settle_delay: Duration::from_millis(800),
            ready_markers: vec!["Codex".to_owned(), "codex".to_owned(), ">".to_owned()],
            auto_confirm: None,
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
                let label = extract_codex_label(trimmed)
                    .or_else(|| pending_label.take())
                    .unwrap_or_else(|| "usage".to_owned());
                let reset_text = find_nearby_reset(lines, idx, 2);
                windows.push(build_window(label, pct, kind, reset_text));
                pending_label = None;
                continue;
            }

            if let Some(label) = extract_codex_label(trimmed) {
                pending_label = Some(label);
            }
        }

        if windows.is_empty() {
            if let Some(err_line) = detect_error(lines) {
                return Err(err_line);
            }
            return Err("no Codex usage data found on screen".to_owned());
        }

        Ok(windows)
    }
}

fn extract_codex_label(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if lower.contains("5h") || lower.contains("5-hour") || lower.contains("5 hour") {
        return Some("5h".to_owned());
    }
    if lower.contains("weekly") || lower.contains("7d") || lower.contains("week") {
        return Some("weekly".to_owned());
    }
    None
}

fn detect_error(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("not logged in")
            || lower.contains("sign in")
            || lower.contains("rate limit unavailable")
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
    fn parses_5h_and_weekly_windows() {
        let screen = render(
            b"\x1b[1mCodex Rate Limits\x1b[0m\r\n\
              5h limit: 78% left (resets 18:45)\r\n\
              Weekly limit: 40% used\r\n\
              resets Dec 3 at 00:00\r\n",
        );

        let windows = CodexProvider
            .parse_screen(&screen)
            .expect("should parse codex usage");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5h");
        assert_eq!(windows[0].remaining_pct, 78.0);
        assert_eq!(windows[0].used_pct, 22.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("resets 18:45)"));
        assert_eq!(windows[1].label, "weekly");
        assert_eq!(windows[1].used_pct, 40.0);
        assert_eq!(
            windows[1].reset_text.as_deref(),
            Some("resets Dec 3 at 00:00")
        );
    }

    #[test]
    fn returns_error_on_auth_screen() {
        let screen = render(b"\x1b[31mError: Please sign in to Codex\x1b[0m\r\n");
        let err = CodexProvider
            .parse_screen(&screen)
            .expect_err("auth error should fail");
        assert!(err.contains("sign in"));
    }

    #[test]
    fn returns_error_on_incomplete_screen() {
        let screen = render(b"OpenAI Codex\r\n> \r\n");
        assert!(CodexProvider.parse_screen(&screen).is_err());
    }
}
