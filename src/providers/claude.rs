//! Claude Code (`/usage`) provider implementation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::model::{ProviderId, QuotaWindow};
use crate::providers::{
    Provider, build_window, find_nearby_reset, home_dir, parse_compact_statusline, parse_pct_line,
};
use crate::pty_probe::PtyCommand;

/// Provider adapter for the `claude` CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeProvider;

impl Provider for ClaudeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn binary_name(&self) -> &'static str {
        "claude"
    }

    fn session_dirs(&self, sandbox: &Path) -> Vec<PathBuf> {
        let Some(home) = home_dir() else {
            return Vec::new();
        };
        let slug = sandbox
            .to_string_lossy()
            .replace(['/', '\\', ':', '.', '_'], "-");
        vec![home.join(".claude").join("projects").join(slug)]
    }

    fn build_command(&self, binary: PathBuf) -> PtyCommand {
        PtyCommand {
            program: binary,
            args: Vec::new(),
            env_remove: vec!["CLAUDECODE".to_owned(), "CLAUDE_CODE_ENTRYPOINT".to_owned()],
            env_set: Vec::new(),
            trigger_command: "/usage\r".to_owned(),
            exit_sequences: vec![
                "\x1b".to_owned(),
                "/exit\r".to_owned(),
                "\x03".to_owned(),
                "\x04".to_owned(),
            ],
            settle_delay: Duration::from_millis(800),
            ready_markers: vec![
                "Claude".to_owned(),
                "?>".to_owned(),
                ">".to_owned(),
                "Try".to_owned(),
            ],
            auto_confirm: Some(("trust this folder".to_owned(), "\x1b[B\r".to_owned())),
        }
    }

    fn parse_screen(&self, lines: &[String]) -> Result<Vec<QuotaWindow>, String> {
        for raw in lines {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let compact = parse_compact_statusline(trimmed);
            if !compact.is_empty() {
                return Ok(compact);
            }
        }

        let mut windows = Vec::new();
        let mut pending_label: Option<String> = None;

        for (idx, raw) in lines.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some((pct, kind)) = parse_pct_line(trimmed) {
                let label = extract_claude_label(trimmed)
                    .or_else(|| pending_label.take())
                    .unwrap_or_else(|| "usage".to_owned());
                let reset_text = find_nearby_reset(lines, idx, 2);
                windows.push(build_window(label, pct, kind, reset_text));
                pending_label = None;
                continue;
            }

            if let Some(label) = extract_claude_label(trimmed) {
                pending_label = Some(label);
            }
        }

        if windows.is_empty() {
            if let Some(err_line) = detect_error(lines) {
                return Err(err_line);
            }
            return Err("no Claude usage data found on screen".to_owned());
        }

        Ok(windows)
    }
}

fn extract_claude_label(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if lower.contains("current session") || lower.contains("5h") || lower.contains("5-hour") {
        return Some("5h".to_owned());
    }
    if lower.contains("sonnet") {
        return Some("weekly (Sonnet)".to_owned());
    }
    if lower.contains("opus") {
        return Some("weekly (Opus)".to_owned());
    }
    if lower.contains("haiku") {
        return Some("weekly (Haiku)".to_owned());
    }
    if lower.contains("current week") || lower.contains("weekly") || lower.contains("7d") {
        return Some("weekly".to_owned());
    }
    None
}

fn detect_error(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("not logged in")
            || lower.contains("please log in")
            || lower.contains("authentication")
            || lower.contains("failed to load usage")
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
            b"\x1b[1mSettings: Status  Config  Usage\x1b[0m\r\n\
              \r\n\
              Current session\r\n\
              \x1b[32m\xe2\x96\x88\xe2\x96\x88\xe2\x96\x88\xe2\x96\x91\xe2\x96\x91\x1b[0m  35% used\r\n\
              Resets 3:00pm (Asia/Bangkok)\r\n\
              \r\n\
              Current week (all models)\r\n\
              \x1b[33m\xe2\x96\x88\xe2\x96\x88\xe2\x96\x88\xe2\x96\x88\xe2\x96\x91\x1b[0m  72% used\r\n\
              Resets Dec 2 at 9:00am (Asia/Bangkok)\r\n\
              \r\n\
              Current week (Sonnet only)\r\n\
              \x1b[32m\xe2\x96\x88\xe2\x96\x91\xe2\x96\x91\xe2\x96\x91\xe2\x96\x91\x1b[0m  14% used\r\n",
        );

        let windows = ClaudeProvider
            .parse_screen(&screen)
            .expect("should parse claude usage");
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].label, "5h");
        assert_eq!(windows[0].used_pct, 35.0);
        assert_eq!(
            windows[0].reset_text.as_deref(),
            Some("Resets 3:00pm (Asia/Bangkok)")
        );
        assert_eq!(windows[1].label, "weekly");
        assert_eq!(windows[1].used_pct, 72.0);
        assert_eq!(windows[2].label, "weekly (Sonnet)");
        assert_eq!(windows[2].used_pct, 14.0);
    }

    #[test]
    fn returns_error_on_auth_failure_screen() {
        let screen = render(b"\x1b[31mError: Not logged in. Please run `claude login`.\x1b[0m\r\n");
        let err = ClaudeProvider
            .parse_screen(&screen)
            .expect_err("auth error should fail");
        assert!(err.contains("Not logged in"));
    }

    #[test]
    fn returns_error_on_empty_screen() {
        let screen = render(b"\r\n\r\n");
        assert!(ClaudeProvider.parse_screen(&screen).is_err());
    }

    #[test]
    fn parses_compact_statusline_screen() {
        let screen = render("Opus 5.5 │ 5h 37% (2h27m) · wk 52% (4d13h)\r\n".as_bytes());
        let windows = ClaudeProvider
            .parse_screen(&screen)
            .expect("should parse claude compact statusline");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5h");
        assert_eq!(windows[0].used_pct, 37.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("2h27m"));
        assert_eq!(windows[1].label, "weekly");
        assert_eq!(windows[1].used_pct, 52.0);
        assert_eq!(windows[1].reset_text.as_deref(), Some("4d13h"));
    }

    #[test]
    fn session_dirs_replaces_slashes_dots_and_underscores() {
        let dirs = ClaudeProvider.session_dirs(Path::new("/home/user/.cache/hmtl_sandbox"));
        assert_eq!(dirs.len(), 1);
        assert_eq!(
            dirs[0].file_name().and_then(|n| n.to_str()),
            Some("-home-user--cache-hmtl-sandbox")
        );
    }

    #[test]
    fn session_dirs_replaces_windows_separators_and_colons() {
        let dirs =
            ClaudeProvider.session_dirs(Path::new(r"C:\Users\alice\AppData\Local\hmtl\sandbox"));
        assert_eq!(dirs.len(), 1);
        assert_eq!(
            dirs[0].file_name().and_then(|n| n.to_str()),
            Some("C--Users-alice-AppData-Local-hmtl-sandbox")
        );
    }
}
