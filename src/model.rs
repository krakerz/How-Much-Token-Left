//! Core domain types for quota tracking across coding agent providers.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Supported CLI coding agent providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Claude,
    Agy,
    Opencode,
    Codex,
    Gemini,
}

impl ProviderId {
    /// All supported providers in canonical display order.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Agy,
        Self::Opencode,
        Self::Codex,
        Self::Gemini,
    ];

    /// Canonical lowercase identifier used in config, CLI, and JSON.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }

    /// Human-readable provider name for terminal and UI output.
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Agy => "Antigravity",
            Self::Opencode => "OpenCode",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini",
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`ProviderId`] from a string.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown provider '{0}'")]
pub struct ParseProviderError(String);

impl FromStr for ProviderId {
    type Err = ParseProviderError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("claude") {
            Ok(Self::Claude)
        } else if trimmed.eq_ignore_ascii_case("agy") {
            Ok(Self::Agy)
        } else if trimmed.eq_ignore_ascii_case("opencode") {
            Ok(Self::Opencode)
        } else if trimmed.eq_ignore_ascii_case("codex") {
            Ok(Self::Codex)
        } else if trimmed.eq_ignore_ascii_case("gemini") {
            Ok(Self::Gemini)
        } else {
            Err(ParseProviderError(trimmed.to_owned()))
        }
    }
}

/// Usage metrics for a single rate-limit or quota window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub label: String,
    pub used_pct: f32,
    pub remaining_pct: f32,
    pub reset_text: Option<String>,
    pub reset_at: Option<DateTime<Utc>>,
}

impl QuotaWindow {
    /// Constructs a [`QuotaWindow`] from a used percentage, clamping to `0.0..=100.0`.
    #[must_use]
    pub fn from_used(
        label: impl Into<String>,
        used_pct: f32,
        reset_text: Option<String>,
        reset_at: Option<DateTime<Utc>>,
    ) -> Self {
        let used = clamp_pct(used_pct);
        let remaining = clamp_pct(100.0 - used);
        Self {
            label: label.into(),
            used_pct: used,
            remaining_pct: remaining,
            reset_text,
            reset_at,
        }
    }

    /// Constructs a [`QuotaWindow`] from a remaining percentage, clamping to `0.0..=100.0`.
    #[must_use]
    pub fn from_remaining(
        label: impl Into<String>,
        remaining_pct: f32,
        reset_text: Option<String>,
        reset_at: Option<DateTime<Utc>>,
    ) -> Self {
        let remaining = clamp_pct(remaining_pct);
        let used = clamp_pct(100.0 - remaining);
        Self {
            label: label.into(),
            used_pct: used,
            remaining_pct: remaining,
            reset_text,
            reset_at,
        }
    }
}

fn clamp_pct(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 100.0)
    }
}

/// Quota status report for a single provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaReport {
    pub provider: ProviderId,
    pub installed: bool,
    pub windows: Vec<QuotaWindow>,
    pub fetched_at: DateTime<Utc>,
    pub error: Option<String>,
}

impl QuotaReport {
    /// Returns the highest used percentage across all windows, or `None` if empty.
    #[must_use]
    pub fn max_used_pct(&self) -> Option<f32> {
        self.windows.iter().map(|w| w.used_pct).reduce(f32::max)
    }
}

/// Point-in-time snapshot of quota reports across all queried providers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    pub generated_at: DateTime<Utc>,
    pub reports: Vec<QuotaReport>,
}

impl QuotaSnapshot {
    /// Returns a copy of this snapshot containing only reports for `enabled` providers.
    #[must_use]
    pub fn filtered(&self, enabled: &[ProviderId]) -> Self {
        Self {
            generated_at: self.generated_at,
            reports: self
                .reports
                .iter()
                .filter(|r| enabled.contains(&r.provider))
                .cloned()
                .collect(),
        }
    }

    /// Returns `true` if every provider in `enabled` has a report in this snapshot.
    #[must_use]
    pub fn covers_providers(&self, enabled: &[ProviderId]) -> bool {
        enabled
            .iter()
            .all(|p| self.reports.iter().any(|r| r.provider == *p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn provider_id_parsing_and_display() {
        assert_eq!(ProviderId::ALL.len(), 5);
        for provider in ProviderId::ALL {
            let rendered = provider.to_string();
            let parsed: ProviderId = rendered.parse().expect("canonical name should parse");
            assert_eq!(parsed, provider);
            assert!(!provider.display_name().is_empty());
        }

        assert_eq!(
            "CLAUDE".parse::<ProviderId>().expect("case-insensitive"),
            ProviderId::Claude
        );
        assert_eq!(
            " agy ".parse::<ProviderId>().expect("trimmed"),
            ProviderId::Agy
        );
        assert!("unknown".parse::<ProviderId>().is_err());
    }

    #[test]
    fn quota_window_clamping() {
        let low = QuotaWindow::from_used("5h", -15.0, None, None);
        assert_eq!(low.used_pct, 0.0);
        assert_eq!(low.remaining_pct, 100.0);

        let high = QuotaWindow::from_used("5h", 142.5, None, None);
        assert_eq!(high.used_pct, 100.0);
        assert_eq!(high.remaining_pct, 0.0);

        let nan_used = QuotaWindow::from_used("5h", f32::NAN, None, None);
        assert_eq!(nan_used.used_pct, 0.0);
        assert_eq!(nan_used.remaining_pct, 100.0);

        let rem_high = QuotaWindow::from_remaining("daily", 120.0, None, None);
        assert_eq!(rem_high.remaining_pct, 100.0);
        assert_eq!(rem_high.used_pct, 0.0);

        let rem_nan = QuotaWindow::from_remaining("daily", f32::NAN, None, None);
        assert_eq!(rem_nan.remaining_pct, 0.0);
        assert_eq!(rem_nan.used_pct, 100.0);
    }

    #[test]
    fn report_max_used_pct() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        let empty = QuotaReport {
            provider: ProviderId::Claude,
            installed: true,
            windows: Vec::new(),
            fetched_at: now,
            error: None,
        };
        assert_eq!(empty.max_used_pct(), None);

        let populated = QuotaReport {
            provider: ProviderId::Claude,
            installed: true,
            windows: vec![
                QuotaWindow::from_used("5h", 25.0, None, None),
                QuotaWindow::from_used("7d", 72.5, Some("in 3d".to_owned()), None),
            ],
            fetched_at: now,
            error: None,
        };
        assert_eq!(populated.max_used_pct(), Some(72.5));
    }

    #[test]
    fn snapshot_json_round_trip() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        let snapshot = QuotaSnapshot {
            generated_at: now,
            reports: vec![QuotaReport {
                provider: ProviderId::Codex,
                installed: true,
                windows: vec![QuotaWindow::from_used(
                    "session",
                    40.0,
                    Some("2h".to_owned()),
                    Some(now),
                )],
                fetched_at: now,
                error: None,
            }],
        };

        let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
        let decoded: QuotaSnapshot = serde_json::from_str(&json).expect("deserialize snapshot");
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn snapshot_filtered_and_covers_providers() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        let make_report = |provider: ProviderId| QuotaReport {
            provider,
            installed: true,
            windows: Vec::new(),
            fetched_at: now,
            error: None,
        };
        let snapshot = QuotaSnapshot {
            generated_at: now,
            reports: vec![
                make_report(ProviderId::Claude),
                make_report(ProviderId::Codex),
                make_report(ProviderId::Gemini),
            ],
        };

        let subset = snapshot.filtered(&[ProviderId::Claude, ProviderId::Gemini]);
        assert_eq!(subset.generated_at, now);
        assert_eq!(subset.reports.len(), 2);
        assert_eq!(subset.reports[0].provider, ProviderId::Claude);
        assert_eq!(subset.reports[1].provider, ProviderId::Gemini);

        let empty = snapshot.filtered(&[]);
        assert!(empty.reports.is_empty());

        let all = snapshot.filtered(&[ProviderId::Claude, ProviderId::Codex, ProviderId::Gemini]);
        assert_eq!(all.reports.len(), 3);

        assert!(snapshot.covers_providers(&[]));
        assert!(snapshot.covers_providers(&[ProviderId::Claude, ProviderId::Gemini]));
        assert!(!snapshot.covers_providers(&[ProviderId::Claude, ProviderId::Agy]));
    }
}
