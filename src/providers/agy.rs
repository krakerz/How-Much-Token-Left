//! Antigravity (`agy /usage`) provider implementation.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::model::{ProviderId, QuotaWindow};
use crate::providers::{
    PctKind, Provider, build_window, extract_inline_label, find_nearby_reset, home_dir,
    parse_compact_statusline, parse_pct_line,
};
use crate::pty_probe::PtyCommand;

static BAR_PCT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\]\s*(\d+(?:\.\d+)?)\s*%").expect("bar pct regex must compile"));

static STANDALONE_PCT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(\d+(?:\.\d+)?)\s*%\s*$").expect("standalone pct regex must compile")
});

/// Provider adapter for the `agy` CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgyProvider;

impl Provider for AgyProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Agy
    }

    fn binary_name(&self) -> &'static str {
        "agy"
    }

    fn session_dirs(&self, _sandbox: &Path) -> Vec<PathBuf> {
        let Some(home) = home_dir() else {
            return Vec::new();
        };
        let base = home.join(".gemini").join("antigravity-cli");
        vec![base.join("conversations"), base.join("brain")]
    }

    fn build_command(&self, binary: PathBuf) -> PtyCommand {
        PtyCommand {
            program: binary,
            args: Vec::new(),
            env_remove: Vec::new(),
            env_set: Vec::new(),
            trigger_command: "/quota\r".to_owned(),
            exit_sequences: vec![
                "\x1b".to_owned(),
                "/exit\r".to_owned(),
                "\x03".to_owned(),
                "\x04".to_owned(),
            ],
            settle_delay: Duration::from_millis(800),
            ready_markers: vec!["? for shortcuts".to_owned(), "shift+tab".to_owned()],
            auto_confirm: Some(("esc to dismiss".to_owned(), "\x1b".to_owned())),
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
        let mut current_group: Option<String> = None;
        let mut pending_limit: Option<(&'static str, PctKind)> = None;
        let mut pending_label: Option<String> = None;

        for (idx, raw) in lines.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some((window_label, kind)) = pending_limit
                && let Some(pct) = parse_bar_pct(trimmed)
            {
                let label = match &current_group {
                    Some(group) => format!("{group} · {window_label}"),
                    None => window_label.to_owned(),
                };
                let reset_text = find_nearby_reset(lines, idx, 2);
                windows.push(build_window(label, pct, kind, reset_text));
                pending_limit = None;
                pending_label = None;
                continue;
            }

            if let Some((pct, kind)) = parse_pct_line(trimmed) {
                let label = extract_inline_label(trimmed)
                    .or_else(|| pending_label.take())
                    .unwrap_or_else(|| "quota".to_owned());
                let reset_text = find_nearby_reset(lines, idx, 2);
                windows.push(build_window(label, pct, kind, reset_text));
                pending_label = None;
                pending_limit = None;
                continue;
            }

            if let Some(group) = parse_model_group_heading(trimmed) {
                current_group = Some(group);
                pending_limit = None;
                pending_label = None;
            } else if let Some(limit) = parse_limit_heading(trimmed) {
                pending_limit = Some(limit);
            } else if looks_like_heading(trimmed) {
                pending_label = Some(trimmed.trim_end_matches(':').to_owned());
            }
        }

        if windows.is_empty() {
            if let Some(err_line) = detect_error(lines) {
                return Err(err_line);
            }
            return Err("no Antigravity usage data found on screen".to_owned());
        }

        Ok(windows)
    }
}

fn parse_model_group_heading(line: &str) -> Option<String> {
    if line == "GEMINI MODELS" {
        return Some("Gemini".to_owned());
    }
    if line == "CLAUDE AND GPT MODELS" {
        return Some("Claude & GPT".to_owned());
    }
    let prefix = line.strip_suffix(" MODELS")?.trim();
    if prefix.is_empty()
        || line.chars().any(|c| c.is_lowercase())
        || !prefix.chars().any(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let normalized = prefix
        .split_whitespace()
        .map(|word| {
            if word == "AND" {
                "&".to_owned()
            } else {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(&chars.as_str().to_lowercase());
                        out
                    }
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(normalized)
}

fn parse_limit_heading(line: &str) -> Option<(&'static str, PctKind)> {
    if line.starts_with('│') || line.starts_with('└') {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    let kind = if lower.contains("used") {
        PctKind::Used
    } else if lower.contains("remaining") {
        PctKind::Remaining
    } else {
        return None;
    };

    if lower.contains("weekly") {
        Some(("weekly", kind))
    } else if lower.contains("five hour") || lower.contains("5h") || lower.contains("5-hour") {
        Some(("5h", kind))
    } else {
        None
    }
}

fn parse_bar_pct(line: &str) -> Option<f32> {
    let caps = BAR_PCT_RE
        .captures(line)
        .or_else(|| STANDALONE_PCT_RE.captures(line))?;
    caps.get(1)?.as_str().parse().ok()
}

fn looks_like_heading(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    !lower.starts_with("reset")
        && !lower.starts_with("error")
        && !line.starts_with('>')
        && (lower.contains("gemini")
            || lower.contains("claude")
            || lower.contains("tier")
            || lower.contains("model")
            || lower.contains("quota")
            || lower.contains("pro")
            || lower.contains("flash"))
}

fn detect_error(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("not authenticated")
            || lower.contains("unauthorized")
            || lower.contains("failed to fetch")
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
    fn parses_multi_model_usage_screen() {
        let screen = render(
            b"\x1b[1;36mAntigravity Quota\x1b[0m\r\n\
              Gemini 2.5 Pro: 82% remaining\r\n\
              Resets in 4h 12m\r\n\
              Claude Sonnet 4: 45% used\r\n\
              Resets in 2h 05m\r\n",
        );

        let windows = AgyProvider
            .parse_screen(&screen)
            .expect("should parse agy usage");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Gemini 2.5 Pro");
        assert_eq!(windows[0].remaining_pct, 82.0);
        assert_eq!(windows[0].used_pct, 18.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("Resets in 4h 12m"));
        assert_eq!(windows[1].label, "Claude Sonnet 4");
        assert_eq!(windows[1].used_pct, 45.0);
    }

    #[test]
    fn returns_error_on_error_screen() {
        let screen = render(b"\x1b[31mError: Failed to fetch quota from server\x1b[0m\r\n");
        let err = AgyProvider
            .parse_screen(&screen)
            .expect_err("error screen should fail");
        assert!(err.contains("Failed to fetch quota"));
    }

    #[test]
    fn returns_error_on_incomplete_screen() {
        let screen = render(b"Antigravity CLI v1.0\r\n>\r\n");
        assert!(AgyProvider.parse_screen(&screen).is_err());
    }

    #[test]
    fn parses_compact_statusline_screen() {
        let screen = render("5h 42% (2h27m) · wk 29% (5d18h) │ 0 tokens\r\n".as_bytes());
        let windows = AgyProvider
            .parse_screen(&screen)
            .expect("should parse agy compact statusline");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5h");
        assert_eq!(windows[0].used_pct, 42.0);
        assert_eq!(windows[0].reset_text.as_deref(), Some("2h27m"));
        assert_eq!(windows[1].label, "weekly");
        assert_eq!(windows[1].used_pct, 29.0);
        assert_eq!(windows[1].reset_text.as_deref(), Some("5d18h"));
    }

    #[test]
    fn parses_models_and_quota_screen() {
        let screen = render(
            "└ Models & Quota\r\n\
              \r\n\
              Account: user@example.com\r\n\
              \r\n\
              GEMINI MODELS\r\n\
              Models within this group: Gemini 4 Neon, Gemini 4 Carbon\r\n\
              \r\n\
              Weekly Limit Remaining\r\n\
              [████████████░░░░░░░░░░] 35.93%\r\n\
              Refreshes in 3d 21h 49m\r\n\
              \r\n\
              Five Hour Limit Remaining\r\n\
              [████████████████████░░] 92.27%\r\n\
              Refreshes in 3h 14m\r\n\
              \r\n\
              CLAUDE AND GPT MODELS\r\n\
              Models within this group: Claude Opus 5.5, Claude Sonnet 5.5\r\n\
              \r\n\
              Weekly Limit Remaining\r\n\
              [███████████░░░░░░░░░░░] 50.00%\r\n\
              Refreshes in 3d 16h 20m\r\n"
                .as_bytes(),
        );

        let windows = AgyProvider
            .parse_screen(&screen)
            .expect("should parse agy Models & Quota screen");
        assert_eq!(windows.len(), 3);

        assert_eq!(windows[0].label, "Gemini · weekly");
        assert!((windows[0].remaining_pct - 35.93).abs() < 0.01);
        assert!((windows[0].used_pct - 64.07).abs() < 0.01);
        assert_eq!(
            windows[0].reset_text.as_deref(),
            Some("Refreshes in 3d 21h 49m")
        );

        assert_eq!(windows[1].label, "Gemini · 5h");
        assert!((windows[1].remaining_pct - 92.27).abs() < 0.01);
        assert!((windows[1].used_pct - 7.73).abs() < 0.01);
        assert_eq!(
            windows[1].reset_text.as_deref(),
            Some("Refreshes in 3h 14m")
        );

        assert_eq!(windows[2].label, "Claude & GPT · weekly");
        assert!((windows[2].remaining_pct - 50.0).abs() < 0.01);
        assert!((windows[2].used_pct - 50.0).abs() < 0.01);
        assert_eq!(
            windows[2].reset_text.as_deref(),
            Some("Refreshes in 3d 16h 20m")
        );
    }
}
