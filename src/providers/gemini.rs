//! Gemini CLI (`/stats model`) provider implementation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::model::{ProviderId, QuotaWindow};
use crate::providers::{
    Provider, build_window, extract_inline_label, find_nearby_reset, home_dir, parse_pct_line,
};
use crate::pty_probe::PtyCommand;

/// Provider adapter for the `gemini` CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct GeminiProvider;

impl Provider for GeminiProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn binary_name(&self) -> &'static str {
        "gemini"
    }

    fn session_dirs(&self, _sandbox: &Path) -> Vec<PathBuf> {
        let Some(home) = home_dir() else {
            return Vec::new();
        };
        vec![home.join(".gemini").join("tmp")]
    }

    fn build_command(&self, binary: PathBuf) -> PtyCommand {
        PtyCommand {
            program: binary,
            args: Vec::new(),
            env_remove: Vec::new(),
            env_set: Vec::new(),
            trigger_command: "/stats model\r".to_owned(),
            exit_sequences: vec![
                "\x1b".to_owned(),
                "/exit\r".to_owned(),
                "\x03".to_owned(),
                "\x04".to_owned(),
            ],
            settle_delay: Duration::from_millis(800),
            ready_markers: vec!["Gemini".to_owned(), "gemini".to_owned(), ">".to_owned()],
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
                let label = extract_inline_label(trimmed)
                    .or_else(|| pending_label.take())
                    .unwrap_or_else(|| "quota".to_owned());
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
            return Err("no Gemini usage data found on screen".to_owned());
        }

        Ok(windows)
    }
}

fn looks_like_heading(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    !lower.starts_with("reset")
        && !lower.starts_with("error")
        && !line.starts_with('>')
        && (lower.contains("gemini")
            || lower.contains("flash")
            || lower.contains("pro")
            || lower.contains("daily")
            || lower.contains("quota"))
}

fn detect_error(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("not logged in")
            || lower.contains("authentication")
            || lower.contains("quota unavailable")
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
    fn parses_model_quota_screen() {
        let screen = render(
            b"\x1b[1;34mGemini CLI Quota\x1b[0m\r\n\
              gemini-2.5-pro: 92% left\r\n\
              Resets in 22h 15m\r\n\
              gemini-2.5-flash: 15% used\r\n\
              Resets in 22h 15m\r\n",
        );

        let windows = GeminiProvider
            .parse_screen(&screen)
            .expect("should parse gemini usage");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "gemini-2.5-pro");
        assert_eq!(windows[0].remaining_pct, 92.0);
        assert_eq!(windows[0].used_pct, 8.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("Resets in 22h 15m"));
        assert_eq!(windows[1].label, "gemini-2.5-flash");
        assert_eq!(windows[1].used_pct, 15.0);
    }

    #[test]
    fn returns_error_on_auth_screen() {
        let screen = render(b"\x1b[31mError: Authentication required\x1b[0m\r\n");
        let err = GeminiProvider
            .parse_screen(&screen)
            .expect_err("auth error should fail");
        assert!(err.contains("Authentication required"));
    }

    #[test]
    fn returns_error_on_incomplete_screen() {
        let screen = render(b"Gemini CLI\r\n> \r\n");
        assert!(GeminiProvider.parse_screen(&screen).is_err());
    }
}
