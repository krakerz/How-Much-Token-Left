//! Desktop notifications when a provider's weekly quota window resets.

use std::path::Path;

use anyhow::Result;

use crate::cache;
use crate::model::{ProviderId, QuotaReport, QuotaSnapshot, QuotaWindow};

/// Minimum drop in used percentage that counts as a reset.
const RESET_MIN_DROP_PCT: f32 = 10.0;
/// A window that falls below this from at least this value also counts as a reset.
const RESET_NEAR_ZERO_PCT: f32 = 1.0;

/// Weekly windows of one provider that reset between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeeklyReset {
    pub provider: ProviderId,
    pub labels: Vec<String>,
}

fn is_weekly(window: &QuotaWindow) -> bool {
    window.label.to_lowercase().contains("week")
}

fn window_was_reset(old: &QuotaWindow, new: &QuotaWindow) -> bool {
    let drop = old.used_pct - new.used_pct;
    drop > 0.0
        && (drop >= RESET_MIN_DROP_PCT
            || (new.used_pct < RESET_NEAR_ZERO_PCT && old.used_pct >= RESET_NEAR_ZERO_PCT))
}

fn report_resets(old: &QuotaReport, new: &QuotaReport) -> Vec<String> {
    new.windows
        .iter()
        .filter(|w| is_weekly(w))
        .filter(|w| {
            old.windows
                .iter()
                .find(|o| o.label == w.label)
                .is_some_and(|o| window_was_reset(o, w))
        })
        .map(|w| w.label.clone())
        .collect()
}

/// Compares two snapshots and returns the weekly windows that reset in between.
///
/// `reset_at` is not populated by the probes, so a reset is inferred from a
/// clear drop in used percentage. Reports with an error, or without a
/// counterpart in `old`, are ignored.
#[must_use]
pub fn detect_weekly_resets(old: &QuotaSnapshot, new: &QuotaSnapshot) -> Vec<WeeklyReset> {
    new.reports
        .iter()
        .filter(|r| r.error.is_none())
        .filter_map(|r| {
            let prev = old.reports.iter().find(|o| o.provider == r.provider)?;
            let labels = report_resets(prev, r);
            (!labels.is_empty()).then_some(WeeklyReset {
                provider: r.provider,
                labels,
            })
        })
        .collect()
}

fn summary_for(reset: &WeeklyReset) -> String {
    format!("{} weekly quota reset", reset.provider.display_name())
}

fn body_for(reset: &WeeklyReset) -> String {
    format!("Quota renewed: {}", reset.labels.join(", "))
}

/// Escapes text for a PowerShell single-quoted string; `CreateTextNode` takes raw text, so no XML escaping.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn escape_ps(text: &str) -> String {
    text.replace('\'', "''")
}

/// Shows one desktop notification per provider. Failures only print a warning.
pub fn notify_weekly_resets(resets: &[WeeklyReset]) {
    for reset in resets {
        if let Err(err) = show(&summary_for(reset), &body_for(reset)) {
            eprintln!("warning: failed to show notification: {err:#}");
        }
    }
}

#[cfg(target_os = "linux")]
fn show(summary: &str, body: &str) -> Result<()> {
    use std::collections::HashMap;

    use zbus::blocking::Connection;
    use zbus::zvariant::Value;

    let conn = Connection::session()?;
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "hmtl",
            0u32,
            "",
            summary,
            body,
            Vec::<&str>::new(),
            HashMap::<&str, Value<'_>>::new(),
            -1i32,
        ),
    )?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn show(summary: &str, body: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const APP_ID: &str =
        r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

    let script = format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, \
         ContentType = WindowsRuntime] | Out-Null; \
         [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, \
         ContentType = WindowsRuntime] | Out-Null; \
         $xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent(\
         [Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
         $t = $xml.GetElementsByTagName('text'); \
         $t.Item(0).AppendChild($xml.CreateTextNode('{}')) | Out-Null; \
         $t.Item(1).AppendChild($xml.CreateTextNode('{}')) | Out-Null; \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{}').Show($toast)",
        escape_ps(summary),
        escape_ps(body),
        APP_ID,
    );
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn show(_summary: &str, _body: &str) -> Result<()> {
    Ok(())
}

/// Saves `new` to the cache at `cache_path` and, when `notify` is set, shows
/// a notification for every weekly window that reset since the cached snapshot.
///
/// # Errors
///
/// Returns the error from [`cache::save`]. Problems loading the previous
/// snapshot or showing notifications are not errors.
pub fn save_and_notify(cache_path: &Path, new: &QuotaSnapshot, notify: bool) -> Result<()> {
    let old = if notify {
        cache::load(cache_path).ok().flatten()
    } else {
        None
    };
    cache::save(cache_path, new)?;
    if let Some(old) = old {
        let resets = detect_weekly_resets(&old, new);
        if !resets.is_empty() {
            notify_weekly_resets(&resets);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    fn report(provider: ProviderId, windows: &[(&str, f32)]) -> QuotaReport {
        QuotaReport {
            provider,
            installed: true,
            windows: windows
                .iter()
                .map(|(l, u)| QuotaWindow::from_used(*l, *u, None, None))
                .collect(),
            fetched_at: Utc::now(),
            error: None,
        }
    }

    fn snap(reports: Vec<QuotaReport>) -> QuotaSnapshot {
        QuotaSnapshot {
            generated_at: Utc::now(),
            reports,
        }
    }

    fn one(label: &str, used: f32) -> QuotaSnapshot {
        snap(vec![report(ProviderId::Claude, &[(label, used)])])
    }

    #[test]
    fn large_drop_is_reset() {
        let r = detect_weekly_resets(&one("weekly", 80.0), &one("weekly", 0.0));
        assert_eq!(
            r,
            vec![WeeklyReset {
                provider: ProviderId::Claude,
                labels: vec!["weekly".into()]
            }]
        );
    }

    #[test]
    fn small_value_to_zero_is_reset() {
        let r = detect_weekly_resets(&one("weekly", 3.0), &one("weekly", 0.0));
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn small_drop_is_not_reset() {
        assert!(detect_weekly_resets(&one("weekly", 40.0), &one("weekly", 35.0)).is_empty());
    }

    #[test]
    fn non_weekly_label_ignored() {
        assert!(detect_weekly_resets(&one("5h", 50.0), &one("5h", 45.0)).is_empty());
        assert!(detect_weekly_resets(&one("5h", 90.0), &one("5h", 0.0)).is_empty());
    }

    #[test]
    fn increase_ignored() {
        assert!(detect_weekly_resets(&one("weekly", 10.0), &one("weekly", 60.0)).is_empty());
    }

    #[test]
    fn provider_missing_in_old_ignored() {
        let old = snap(vec![report(ProviderId::Codex, &[("weekly", 80.0)])]);
        assert!(detect_weekly_resets(&old, &one("weekly", 0.0)).is_empty());
    }

    #[test]
    fn errored_new_report_ignored() {
        let mut new = one("weekly", 0.0);
        new.reports[0].error = Some("boom".into());
        assert!(detect_weekly_resets(&one("weekly", 80.0), &new).is_empty());
    }

    #[test]
    fn multiple_labels_grouped_per_provider() {
        let old = snap(vec![report(
            ProviderId::Claude,
            &[("5h", 20.0), ("weekly", 70.0), ("weekly (Sonnet)", 50.0)],
        )]);
        let new = snap(vec![report(
            ProviderId::Claude,
            &[("5h", 5.0), ("weekly", 0.0), ("weekly (Sonnet)", 0.0)],
        )]);
        let r = detect_weekly_resets(&old, &new);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].labels, vec!["weekly", "weekly (Sonnet)"]);
        assert_eq!(summary_for(&r[0]), "Claude weekly quota reset");
        assert_eq!(body_for(&r[0]), "Quota renewed: weekly, weekly (Sonnet)");
    }

    #[test]
    fn escape_doubles_single_quotes_only() {
        assert_eq!(escape_ps("Claude & GPT <it's>"), "Claude & GPT <it''s>");
    }

    #[test]
    fn save_and_notify_saves_without_notify() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.json");
        let s = one("weekly", 5.0);
        save_and_notify(&path, &s, false).unwrap();
        assert_eq!(cache::load(&path).unwrap(), Some(s));
    }
}
