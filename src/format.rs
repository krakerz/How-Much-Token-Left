//! Output formatters for CLI table, pretty JSON, and Waybar JSON.

use std::fmt::Write as _;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::model::{QuotaReport, QuotaSnapshot, QuotaWindow};

const ANSI_GREEN: &str = "\x1b[32m";
const ANSI_YELLOW: &str = "\x1b[33m";
const ANSI_RED: &str = "\x1b[31m";
const ANSI_RESET: &str = "\x1b[0m";

/// Controls whether ANSI color escape sequences are emitted in CLI output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Always,
    Never,
}

#[derive(Debug, Serialize)]
struct WaybarPayload {
    text: String,
    tooltip: String,
    class: &'static str,
    percentage: u8,
}

/// Formats `snapshot` as pretty-printed JSON.
///
/// # Errors
///
/// Returns an error if serialization fails.
pub fn format_json(snapshot: &QuotaSnapshot) -> Result<String> {
    serde_json::to_string_pretty(snapshot).context("serializing snapshot as JSON")
}

/// Formats `snapshot` as an aligned terminal table.
#[must_use]
pub fn format_cli(snapshot: &QuotaSnapshot, color: ColorMode) -> String {
    if snapshot.reports.is_empty() {
        return "No quota data available.".to_owned();
    }

    struct Row {
        provider: String,
        window: String,
        used: String,
        remaining: String,
        reset: String,
        severity: Option<Severity>,
    }

    let mut rows = Vec::new();
    for report in &snapshot.reports {
        let name = report.provider.display_name().to_owned();
        if let Some(err) = &report.error {
            rows.push(Row {
                provider: name,
                window: "-".to_owned(),
                used: "-".to_owned(),
                remaining: "-".to_owned(),
                reset: format!("error: {err}"),
                severity: Some(Severity::Critical),
            });
            continue;
        }

        if report.windows.is_empty() {
            let status = if report.installed {
                "no windows"
            } else {
                "not installed"
            };
            rows.push(Row {
                provider: name,
                window: "-".to_owned(),
                used: "-".to_owned(),
                remaining: "-".to_owned(),
                reset: status.to_owned(),
                severity: None,
            });
            continue;
        }

        for (idx, win) in report.windows.iter().enumerate() {
            rows.push(Row {
                provider: if idx == 0 {
                    name.clone()
                } else {
                    String::new()
                },
                window: win.label.clone(),
                used: format!("{:.1}%", win.used_pct),
                remaining: format!("{:.1}%", win.remaining_pct),
                reset: win.reset_text.clone().unwrap_or_else(|| "-".to_owned()),
                severity: Some(Severity::from_used(win.used_pct)),
            });
        }
    }

    let w_prov = rows
        .iter()
        .map(|r| r.provider.len())
        .max()
        .unwrap_or(0)
        .max("Provider".len());
    let w_win = rows
        .iter()
        .map(|r| r.window.len())
        .max()
        .unwrap_or(0)
        .max("Window".len());
    let w_used = rows
        .iter()
        .map(|r| r.used.len())
        .max()
        .unwrap_or(0)
        .max("Used".len());
    let w_rem = rows
        .iter()
        .map(|r| r.remaining.len())
        .max()
        .unwrap_or(0)
        .max("Remaining".len());

    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<w_prov$}  {:<w_win$}  {:>w_used$}  {:>w_rem$}  Reset",
        "Provider", "Window", "Used", "Remaining"
    );

    for row in rows {
        let used_padded = format!("{:>w_used$}", row.used);
        let used_cell = match (color, row.severity) {
            (ColorMode::Always, Some(sev)) => format!("{}{used_padded}{ANSI_RESET}", sev.ansi()),
            _ => used_padded,
        };
        let reset_cell = match (color, row.severity) {
            (ColorMode::Always, Some(Severity::Critical)) if row.reset.starts_with("error: ") => {
                format!("{ANSI_RED}{}{ANSI_RESET}", row.reset)
            }
            _ => row.reset,
        };
        let _ = writeln!(
            out,
            "{:<w_prov$}  {:<w_win$}  {used_cell}  {:>w_rem$}  {reset_cell}",
            row.provider, row.window, row.remaining
        );
    }

    out.trim_end().to_owned()
}

/// Formats `snapshot` as single-line JSON suitable for a Waybar custom module.
///
/// # Errors
///
/// Returns an error if JSON serialization fails.
pub fn format_waybar(snapshot: &QuotaSnapshot) -> Result<String> {
    let payload = build_waybar_payload(snapshot);
    serde_json::to_string(&payload).context("serializing Waybar JSON")
}

fn build_waybar_payload(snapshot: &QuotaSnapshot) -> WaybarPayload {
    if snapshot.reports.is_empty() {
        return WaybarPayload {
            text: "--".to_owned(),
            tooltip: "No quota data available".to_owned(),
            class: "empty",
            percentage: 0,
        };
    }

    let most_constrained: Option<(&QuotaReport, &QuotaWindow)> = snapshot
        .reports
        .iter()
        .flat_map(|r| r.windows.iter().map(move |w| (r, w)))
        .max_by(|(_, a), (_, b)| a.used_pct.total_cmp(&b.used_pct));

    let has_error = snapshot.reports.iter().any(|r| r.error.is_some());

    let (text, class, percentage) = match most_constrained {
        Some((report, win)) => {
            let rem_pct = win.remaining_pct.round().clamp(0.0, 100.0) as u8;
            let class = match Severity::from_used(win.used_pct) {
                Severity::Ok => "ok",
                Severity::Warning => "warning",
                Severity::Critical => "critical",
            };
            let text = format!("{} {}%", report.provider.display_name(), rem_pct);
            (text, class, rem_pct)
        }
        None if has_error => ("err".to_owned(), "error", 0),
        None => ("--".to_owned(), "empty", 0),
    };

    let mut tooltip_lines = Vec::new();
    for report in &snapshot.reports {
        let name = report.provider.display_name();
        if let Some(err) = &report.error {
            tooltip_lines.push(format!("{name}: error: {err}"));
        } else if report.windows.is_empty() {
            let status = if report.installed {
                "no windows"
            } else {
                "not installed"
            };
            tooltip_lines.push(format!("{name}: {status}"));
        } else {
            for win in &report.windows {
                let reset = win
                    .reset_text
                    .as_deref()
                    .map(|t| format!(" (resets {t})"))
                    .unwrap_or_default();
                tooltip_lines.push(format!(
                    "{name} [{}]: {:.0}% used, {:.0}% left{reset}",
                    win.label, win.used_pct, win.remaining_pct
                ));
            }
        }
    }

    WaybarPayload {
        text,
        tooltip: tooltip_lines.join("\n"),
        class,
        percentage,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Ok,
    Warning,
    Critical,
}

impl Severity {
    fn from_used(used_pct: f32) -> Self {
        if used_pct >= 80.0 {
            Self::Critical
        } else if used_pct >= 50.0 {
            Self::Warning
        } else {
            Self::Ok
        }
    }

    const fn ansi(self) -> &'static str {
        match self {
            Self::Ok => ANSI_GREEN,
            Self::Warning => ANSI_YELLOW,
            Self::Critical => ANSI_RED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderId, QuotaReport, QuotaWindow};
    use chrono::TimeZone;

    fn ts() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc
            .with_ymd_and_hms(2026, 11, 27, 12, 0, 0)
            .unwrap()
    }

    #[test]
    fn format_json_is_pretty() {
        let snapshot = QuotaSnapshot {
            generated_at: ts(),
            reports: Vec::new(),
        };
        let json = format_json(&snapshot).expect("json format");
        assert!(json.contains('\n'));
        assert!(json.contains("\"reports\": []"));
    }

    #[test]
    fn format_cli_empty_and_colored_table() {
        let empty = QuotaSnapshot {
            generated_at: ts(),
            reports: Vec::new(),
        };
        assert_eq!(
            format_cli(&empty, ColorMode::Never),
            "No quota data available."
        );

        let snapshot = QuotaSnapshot {
            generated_at: ts(),
            reports: vec![
                QuotaReport {
                    provider: ProviderId::Claude,
                    installed: true,
                    windows: vec![
                        QuotaWindow::from_used("5h", 25.0, Some("2h".to_owned()), None),
                        QuotaWindow::from_used("7d", 65.0, Some("3d".to_owned()), None),
                    ],
                    fetched_at: ts(),
                    error: None,
                },
                QuotaReport {
                    provider: ProviderId::Codex,
                    installed: true,
                    windows: Vec::new(),
                    fetched_at: ts(),
                    error: Some("timeout".to_owned()),
                },
            ],
        };

        let plain = format_cli(&snapshot, ColorMode::Never);
        assert!(plain.contains("Claude"));
        assert!(plain.contains("25.0%"));
        assert!(plain.contains("error: timeout"));
        assert!(!plain.contains('\x1b'));

        let colored = format_cli(&snapshot, ColorMode::Always);
        assert!(colored.contains(ANSI_GREEN));
        assert!(colored.contains(ANSI_YELLOW));
        assert!(colored.contains(ANSI_RED));
    }

    #[test]
    fn format_waybar_classes_and_single_line() {
        let empty = QuotaSnapshot {
            generated_at: ts(),
            reports: Vec::new(),
        };
        let empty_json = format_waybar(&empty).expect("waybar empty");
        assert!(!empty_json.contains('\n'));
        let parsed: serde_json::Value = serde_json::from_str(&empty_json).unwrap();
        assert_eq!(parsed["class"], "empty");
        assert_eq!(parsed["percentage"], 0);

        let err_only = QuotaSnapshot {
            generated_at: ts(),
            reports: vec![QuotaReport {
                provider: ProviderId::Gemini,
                installed: true,
                windows: Vec::new(),
                fetched_at: ts(),
                error: Some("auth failed".to_owned()),
            }],
        };
        let err_parsed: serde_json::Value =
            serde_json::from_str(&format_waybar(&err_only).unwrap()).unwrap();
        assert_eq!(err_parsed["class"], "error");

        let critical = QuotaSnapshot {
            generated_at: ts(),
            reports: vec![
                QuotaReport {
                    provider: ProviderId::Claude,
                    installed: true,
                    windows: vec![QuotaWindow::from_used("5h", 30.0, None, None)],
                    fetched_at: ts(),
                    error: None,
                },
                QuotaReport {
                    provider: ProviderId::Agy,
                    installed: true,
                    windows: vec![QuotaWindow::from_used("daily", 88.0, None, None)],
                    fetched_at: ts(),
                    error: None,
                },
            ],
        };
        let crit_parsed: serde_json::Value =
            serde_json::from_str(&format_waybar(&critical).unwrap()).unwrap();
        assert_eq!(crit_parsed["class"], "critical");
        assert_eq!(crit_parsed["percentage"], 12);
        assert_eq!(crit_parsed["text"], "Antigravity 12%");
    }
}
