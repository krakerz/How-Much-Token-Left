//! System tray integration (`StatusNotifierItem` via `ksni` on Linux).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;

use crate::cache;
use crate::config::{Config, MIN_REFRESH_SECONDS, MIN_TIMEOUT_SECONDS};
use crate::icons::{TrayStatus, WindowBadgeKind};
use crate::model::{ProviderId, QuotaSnapshot};
use crate::notify;
use crate::providers;

/// Commands sent from the system tray menu or click action to the tray host loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleWindow,
    #[expect(dead_code, reason = "reserved for explicit show-window tray action")]
    ShowWindow,
    RefreshNow,
    Quit,
}

/// Maps a single window's used percentage to a [`TrayStatus`] color.
#[must_use]
pub fn status_for_pct(used_pct: f32) -> TrayStatus {
    if used_pct >= 80.0 {
        TrayStatus::Critical
    } else if used_pct >= 50.0 {
        TrayStatus::Warning
    } else {
        TrayStatus::Ok
    }
}

/// Computes the aggregate [`TrayStatus`] from a [`QuotaSnapshot`].
#[must_use]
pub fn tray_status(snapshot: &QuotaSnapshot) -> TrayStatus {
    let mut max_used: Option<f32> = None;
    for report in &snapshot.reports {
        for win in &report.windows {
            max_used = Some(max_used.map_or(win.used_pct, |cur| cur.max(win.used_pct)));
        }
    }

    match max_used {
        Some(pct) => status_for_pct(pct),
        None => TrayStatus::Idle,
    }
}

/// Icon rendered alongside a tray quota menu entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMenuIcon {
    Provider(ProviderId),
    WindowBadge(WindowBadgeKind, TrayStatus),
}

/// Structured row displayed in the system tray popup menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuEntry {
    pub label: String,
    pub icon: Option<TrayMenuIcon>,
}

fn format_indented_pct(used_pct: f32) -> String {
    let pct = format!("{used_pct:.0}%");
    let pad = 4_usize.saturating_sub(pct.len());
    format!("\u{00A0}\u{00A0}{}{pct}", "\u{00A0}".repeat(pad))
}

/// Builds compact icon-backed tray menu entries: one provider header row followed
/// by indented window rows with color-coded `5h` / `Wk` badge icons.
#[must_use]
pub fn tray_menu_entries(snapshot: &QuotaSnapshot) -> Vec<TrayMenuEntry> {
    let mut entries = Vec::new();
    for report in &snapshot.reports {
        if !report.installed {
            continue;
        }
        let name = report.provider.display_name();
        if !report.windows.is_empty() {
            entries.push(TrayMenuEntry {
                label: name.to_owned(),
                icon: Some(TrayMenuIcon::Provider(report.provider)),
            });
            for win in &report.windows {
                let kind = WindowBadgeKind::from_label(&win.label);
                let status = status_for_pct(win.used_pct);
                let pct_str = format_indented_pct(win.used_pct);
                let label = if matches!(kind, WindowBadgeKind::Other) {
                    format!("{pct_str} · {}", win.label)
                } else {
                    pct_str
                };
                entries.push(TrayMenuEntry {
                    label,
                    icon: Some(TrayMenuIcon::WindowBadge(kind, status)),
                });
            }
        } else if report.error.is_some() {
            entries.push(TrayMenuEntry {
                label: format!("{name} · error"),
                icon: Some(TrayMenuIcon::Provider(report.provider)),
            });
        } else {
            entries.push(TrayMenuEntry {
                label: format!("{name} · no data"),
                icon: Some(TrayMenuIcon::Provider(report.provider)),
            });
        }
    }

    if entries.is_empty() {
        entries.push(TrayMenuEntry {
            label: "No quota data yet".to_owned(),
            icon: None,
        });
    }
    entries
}

/// Formats per-provider summary lines for the tray tooltip and info menu items.
#[must_use]
pub fn tray_summary_lines(snapshot: &QuotaSnapshot) -> Vec<String> {
    let mut lines = Vec::new();
    for report in &snapshot.reports {
        if !report.installed {
            continue;
        }
        let name = report.provider.display_name();
        if !report.windows.is_empty() {
            let windows: Vec<String> = report
                .windows
                .iter()
                .map(|w| format!("{} {:.0}% used", w.label, w.used_pct))
                .collect();
            lines.push(format!("{name}: {}", windows.join(" · ")));
        } else if let Some(err) = &report.error {
            lines.push(format!("{name}: error ({err})"));
        } else {
            lines.push(format!("{name}: no quota data"));
        }
    }

    if lines.is_empty() {
        lines.push("No quota data yet".to_owned());
    }
    lines
}

#[cfg(target_os = "linux")]
mod platform {
    use std::sync::{Arc, mpsc};

    use ksni::blocking::TrayMethods;

    use super::{TrayCommand, TrayMenuIcon, tray_menu_entries, tray_status, tray_summary_lines};
    use crate::icons;
    use crate::model::QuotaSnapshot;

    struct HmtlTray {
        snapshot: QuotaSnapshot,
        /// Toggled on each update so `ksni` emits `LayoutUpdated` instead of
        /// `ItemsPropertiesUpdated`, preventing `libdbusmenu-gtk` from dropping
        /// `icon-data` when a row's percentage label changes.
        layout_flip: bool,
        tx: mpsc::Sender<TrayCommand>,
        repaint: Arc<dyn Fn() + Send + Sync>,
    }

    impl ksni::Tray for HmtlTray {
        fn id(&self) -> String {
            "hmtl".to_owned()
        }

        fn title(&self) -> String {
            "How Much Token Left".to_owned()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let status = tray_status(&self.snapshot);
            icons::tray_icon_pixmaps(status)
                .into_iter()
                .map(|(width, height, data)| ksni::Icon {
                    width,
                    height,
                    data,
                })
                .collect()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: "How Much Token Left".to_owned(),
                description: tray_summary_lines(&self.snapshot).join("\n"),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayCommand::ToggleWindow);
            (self.repaint)();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;

            let mut items: Vec<ksni::MenuItem<Self>> = tray_menu_entries(&self.snapshot)
                .into_iter()
                .map(|entry| {
                    let icon_data = match entry.icon {
                        Some(TrayMenuIcon::Provider(provider)) => {
                            icons::provider_menu_icon_png(provider)
                        }
                        Some(TrayMenuIcon::WindowBadge(kind, status)) => {
                            icons::window_badge_icon_png(kind, status)
                        }
                        None => Vec::new(),
                    };
                    let enabled = entry.icon.is_some();
                    StandardItem {
                        label: entry.label,
                        enabled,
                        icon_data,
                        activate: Box::new(|this: &mut Self| {
                            let _ = this.tx.send(TrayCommand::ToggleWindow);
                            (this.repaint)();
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect();

            items.push(ksni::MenuItem::Separator);
            items.push(
                StandardItem {
                    label: "Show / Hide Window".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        let _ = this.tx.send(TrayCommand::ToggleWindow);
                        (this.repaint)();
                    }),
                    ..Default::default()
                }
                .into(),
            );
            items.push(
                StandardItem {
                    label: "Refresh Now".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        let _ = this.tx.send(TrayCommand::RefreshNow);
                        (this.repaint)();
                    }),
                    ..Default::default()
                }
                .into(),
            );
            items.push(
                StandardItem {
                    label: "Quit".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        let _ = this.tx.send(TrayCommand::Quit);
                        (this.repaint)();
                    }),
                    ..Default::default()
                }
                .into(),
            );
            if self.layout_flip {
                items.push(
                    StandardItem {
                        visible: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            items
        }
    }

    /// Handle to the running system tray service.
    pub struct TrayHandle {
        inner: ksni::blocking::Handle<HmtlTray>,
    }

    impl TrayHandle {
        /// Updates the tray tooltip, icon, and menu with a fresh [`QuotaSnapshot`].
        pub fn update(&self, snapshot: QuotaSnapshot) {
            let _ = self.inner.update(|tray| {
                tray.snapshot = snapshot;
                tray.layout_flip = !tray.layout_flip;
            });
        }
    }

    pub fn spawn_tray(
        snapshot: QuotaSnapshot,
        tx: mpsc::Sender<TrayCommand>,
        repaint: impl Fn() + Send + Sync + 'static,
    ) -> Option<TrayHandle> {
        let tray = HmtlTray {
            snapshot,
            layout_flip: false,
            tx,
            repaint: Arc::new(repaint),
        };
        match tray.spawn() {
            Ok(inner) => Some(TrayHandle { inner }),
            Err(err) => {
                eprintln!("warning: system tray unavailable: {err}");
                None
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::mpsc::{self, TryRecvError};
    use std::thread;
    use std::time::Duration;

    use tray_icon::menu::{
        Icon as MenuIcon, IconMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem,
    };
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };

    use super::{TrayCommand, TrayMenuIcon, tray_menu_entries, tray_status, tray_summary_lines};
    use crate::icons;
    use crate::model::QuotaSnapshot;

    /// Handle to the running Windows system tray service.
    pub struct TrayHandle {
        update_tx: mpsc::Sender<QuotaSnapshot>,
    }

    impl TrayHandle {
        /// Updates the tray tooltip, icon, and menu with a fresh [`QuotaSnapshot`].
        pub fn update(&self, snapshot: QuotaSnapshot) {
            let _ = self.update_tx.send(snapshot);
        }
    }

    struct MenuIds {
        info_items: Vec<MenuId>,
        toggle: MenuId,
        refresh: MenuId,
        quit: MenuId,
    }

    fn build_tray_menu(snapshot: &QuotaSnapshot) -> Result<(Menu, MenuIds), String> {
        let menu = Menu::new();
        let mut info_items = Vec::new();
        let size = icons::MENU_ICON_SIZE as u32;
        for entry in tray_menu_entries(snapshot) {
            let menu_icon = match entry.icon {
                Some(TrayMenuIcon::Provider(provider)) => {
                    let rgba = icons::provider_menu_icon_rgba(provider);
                    MenuIcon::from_rgba(rgba, size, size).ok()
                }
                Some(TrayMenuIcon::WindowBadge(kind, status)) => {
                    let rgba = icons::window_badge_icon_rgba(kind, status);
                    MenuIcon::from_rgba(rgba, size, size).ok()
                }
                None => None,
            };
            let enabled = entry.icon.is_some();
            let item = IconMenuItem::new(entry.label, enabled, menu_icon, None);
            if enabled {
                info_items.push(item.id().clone());
            }
            menu.append(&item).map_err(|e| e.to_string())?;
        }
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;

        let toggle_item = MenuItem::new("Show / Hide Window", true, None);
        let refresh_item = MenuItem::new("Refresh Now", true, None);
        let quit_item = MenuItem::new("Quit", true, None);

        let ids = MenuIds {
            info_items,
            toggle: toggle_item.id().clone(),
            refresh: refresh_item.id().clone(),
            quit: quit_item.id().clone(),
        };

        menu.append(&toggle_item).map_err(|e| e.to_string())?;
        menu.append(&refresh_item).map_err(|e| e.to_string())?;
        menu.append(&quit_item).map_err(|e| e.to_string())?;

        Ok((menu, ids))
    }

    fn build_tray_icon(snapshot: &QuotaSnapshot) -> Result<Icon, String> {
        let status = tray_status(snapshot);
        let rgba = icons::tray_icon_rgba(status, 32);
        Icon::from_rgba(rgba, 32, 32).map_err(|e| e.to_string())
    }

    pub fn spawn_tray(
        snapshot: QuotaSnapshot,
        tx: mpsc::Sender<TrayCommand>,
        repaint: impl Fn() + Send + Sync + 'static,
    ) -> Option<TrayHandle> {
        let (update_tx, update_rx) = mpsc::channel::<QuotaSnapshot>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

        thread::spawn(move || {
            let icon = match build_tray_icon(&snapshot) {
                Ok(icon) => icon,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };
            let (menu, mut ids) = match build_tray_menu(&snapshot) {
                Ok(pair) => pair,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };
            let tooltip = tray_summary_lines(&snapshot).join("\n");

            let tray_icon = match TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(&tooltip)
                .with_icon(icon)
                .build()
            {
                Ok(tray) => tray,
                Err(err) => {
                    let _ = ready_tx.send(Err(err.to_string()));
                    return;
                }
            };

            let _ = ready_tx.send(Ok(()));

            let icon_rx = TrayIconEvent::receiver();
            let menu_rx = MenuEvent::receiver();

            loop {
                // SAFETY: MSG is zero-initialized and PeekMessageW/TranslateMessage/DispatchMessageW
                // pump messages for this thread's hidden tray window.
                unsafe {
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                while let Ok(event) = icon_rx.try_recv() {
                    let toggled = matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } | TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        }
                    );
                    if toggled {
                        let _ = tx.send(TrayCommand::ToggleWindow);
                        repaint();
                    }
                }

                while let Ok(event) = menu_rx.try_recv() {
                    if event.id == ids.toggle || ids.info_items.contains(&event.id) {
                        let _ = tx.send(TrayCommand::ToggleWindow);
                        repaint();
                    } else if event.id == ids.refresh {
                        let _ = tx.send(TrayCommand::RefreshNow);
                        repaint();
                    } else if event.id == ids.quit {
                        let _ = tx.send(TrayCommand::Quit);
                        repaint();
                        return;
                    }
                }

                let mut latest: Option<QuotaSnapshot> = None;
                loop {
                    match update_rx.try_recv() {
                        Ok(snap) => latest = Some(snap),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                if let Some(snap) = latest {
                    if let Ok(new_icon) = build_tray_icon(&snap) {
                        let _ = tray_icon.set_icon(Some(new_icon));
                    }
                    if let Ok((new_menu, new_ids)) = build_tray_menu(&snap) {
                        ids = new_ids;
                        tray_icon.set_menu(Some(Box::new(new_menu)));
                    }
                    let new_tooltip = tray_summary_lines(&snap).join("\n");
                    let _ = tray_icon.set_tooltip(Some(&new_tooltip));
                }

                thread::sleep(Duration::from_millis(25));
            }
        });

        match ready_rx.recv() {
            Ok(Ok(())) => Some(TrayHandle { update_tx }),
            Ok(Err(err)) => {
                eprintln!("warning: system tray unavailable: {err}");
                None
            }
            Err(err) => {
                eprintln!("warning: system tray thread exited: {err}");
                None
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use std::sync::mpsc;

    use super::TrayCommand;
    use crate::model::QuotaSnapshot;

    /// No-op system tray handle on platforms without `StatusNotifierItem`.
    pub struct TrayHandle;

    impl TrayHandle {
        /// Updates the tray state (no-op on this platform).
        pub fn update(&self, _snapshot: QuotaSnapshot) {}
    }

    pub fn spawn_tray(
        _snapshot: QuotaSnapshot,
        _tx: mpsc::Sender<TrayCommand>,
        _repaint: impl Fn() + Send + Sync + 'static,
    ) -> Option<TrayHandle> {
        None
    }
}

pub use platform::TrayHandle;

/// Spawns the system tray icon if supported and available in the current session.
pub fn spawn_tray(
    snapshot: QuotaSnapshot,
    tx: mpsc::Sender<TrayCommand>,
    repaint: impl Fn() + Send + Sync + 'static,
) -> Option<TrayHandle> {
    platform::spawn_tray(snapshot, tx, repaint)
}

/// Runs the Wayland-native system tray host and manages the child GUI window process.
///
/// Returns `Ok(true)` if the tray host ran to completion, or `Ok(false)` if the system
/// tray is unavailable and the caller should fall back to running the GUI directly.
///
/// # Errors
///
/// Returns an error if spawning or polling the child GUI process fails unexpectedly.
pub fn run_tray_host(
    mut cfg: Config,
    config_path: PathBuf,
    custom_config_path: Option<PathBuf>,
    initial_snapshot: QuotaSnapshot,
    start_in_tray: bool,
    trigger_initial_refresh: bool,
) -> Result<bool> {
    let (tray_tx, tray_rx) = mpsc::channel();
    let Some(tray) = spawn_tray(
        initial_snapshot.filtered(&cfg.enabled_providers),
        tray_tx,
        || {},
    ) else {
        return Ok(false);
    };

    let mut snapshot = initial_snapshot;
    let mut child: Option<Child> = None;
    let mut pending_initial_refresh = trigger_initial_refresh;
    let cache_path = cache::default_cache_path().ok();
    let mut last_config_mtime = file_mtime(&config_path);
    let mut last_cache_mtime = cache_path.as_deref().and_then(file_mtime);
    let mut refresh_rx: Option<mpsc::Receiver<Result<QuotaSnapshot>>> = None;
    let mut next_refresh_at =
        Instant::now() + Duration::from_secs(cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));

    if !start_in_tray {
        let refresh = std::mem::take(&mut pending_initial_refresh);
        child = Some(spawn_gui_child(custom_config_path.as_deref(), refresh)?);
    } else if pending_initial_refresh {
        pending_initial_refresh = false;
        refresh_rx = Some(spawn_refresh(&cfg));
    }

    loop {
        match tray_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(TrayCommand::ToggleWindow) => {
                if child.is_some() {
                    terminate_child(&mut child);
                } else {
                    let refresh = std::mem::take(&mut pending_initial_refresh);
                    match spawn_gui_child(custom_config_path.as_deref(), refresh) {
                        Ok(proc) => child = Some(proc),
                        Err(err) => eprintln!("warning: failed to launch GUI window: {err:#}"),
                    }
                }
            }
            Ok(TrayCommand::ShowWindow) => {
                if child.is_none() {
                    let refresh = std::mem::take(&mut pending_initial_refresh);
                    match spawn_gui_child(custom_config_path.as_deref(), refresh) {
                        Ok(proc) => child = Some(proc),
                        Err(err) => eprintln!("warning: failed to launch GUI window: {err:#}"),
                    }
                }
            }
            Ok(TrayCommand::RefreshNow) => {
                if refresh_rx.is_none() {
                    refresh_rx = Some(spawn_refresh(&cfg));
                }
            }
            Ok(TrayCommand::Quit) => {
                terminate_child(&mut child);
                drop(tray);
                return Ok(true);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                terminate_child(&mut child);
                return Ok(true);
            }
        }

        if let Some(proc) = child.as_mut() {
            match proc.try_wait() {
                Ok(Some(status)) => {
                    child = None;
                    if status.code() == Some(i32::from(crate::gui::EXIT_QUIT_ALL)) {
                        drop(tray);
                        return Ok(true);
                    }
                    if status.code() == Some(i32::from(crate::gui::EXIT_RESTART_UPDATE)) {
                        drop(tray);
                        crate::update::relaunch(&crate::update::install_kind())?;
                        return Ok(true);
                    }
                    if let Ok(new_cfg) = Config::load(&config_path) {
                        cfg = new_cfg;
                        last_config_mtime = file_mtime(&config_path);
                        tray.update(snapshot.filtered(&cfg.enabled_providers));
                    }
                    if !cfg.minimize_to_tray {
                        drop(tray);
                        return Ok(true);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("warning: failed to poll GUI child: {err:#}");
                    child = None;
                }
            }
        }

        let mut tray_dirty = false;
        let current_config_mtime = file_mtime(&config_path);
        if current_config_mtime.is_some() && current_config_mtime != last_config_mtime {
            last_config_mtime = current_config_mtime;
            if let Ok(new_cfg) = Config::load(&config_path) {
                cfg = new_cfg;
                next_refresh_at = Instant::now()
                    + Duration::from_secs(cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
                tray_dirty = true;
            }
        }

        if let Some(path) = &cache_path {
            let current_cache_mtime = file_mtime(path);
            if current_cache_mtime.is_some() && current_cache_mtime != last_cache_mtime {
                last_cache_mtime = current_cache_mtime;
                if let Ok(Some(new_snap)) = cache::load(path) {
                    snapshot = new_snap;
                    tray_dirty = true;
                }
            }
        }

        if tray_dirty {
            tray.update(snapshot.filtered(&cfg.enabled_providers));
        }

        if let Some(rx) = &refresh_rx {
            match rx.try_recv() {
                Ok(Ok(new_snap)) => {
                    refresh_rx = None;
                    snapshot = new_snap;
                    last_cache_mtime = cache_path.as_deref().and_then(file_mtime);
                    tray.update(snapshot.filtered(&cfg.enabled_providers));
                    next_refresh_at = Instant::now()
                        + Duration::from_secs(cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
                }
                Ok(Err(err)) => {
                    refresh_rx = None;
                    eprintln!("warning: tray background refresh failed: {err:#}");
                    next_refresh_at = Instant::now()
                        + Duration::from_secs(cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
                }
                Err(TryRecvError::Disconnected) => {
                    refresh_rx = None;
                    next_refresh_at = Instant::now()
                        + Duration::from_secs(cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if Instant::now() >= next_refresh_at && child.is_none() && refresh_rx.is_none() {
            refresh_rx = Some(spawn_refresh(&cfg));
        }
    }
}

fn spawn_gui_child(custom_config_path: Option<&Path>, refresh: bool) -> Result<Child> {
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.env(crate::gui::GUI_CHILD_ENV, "1");
    if let Some(path) = custom_config_path {
        cmd.arg("--config").arg(path);
    }
    if refresh {
        cmd.arg("--refresh");
    }
    Ok(cmd.spawn()?)
}

fn terminate_child(child: &mut Option<Child>) {
    if let Some(mut proc) = child.take() {
        let _ = proc.kill();
        let _ = proc.wait();
    }
}

fn spawn_refresh(cfg: &Config) -> mpsc::Receiver<Result<QuotaSnapshot>> {
    let (tx, rx) = mpsc::channel();
    let enabled = cfg.enabled_providers.clone();
    let timeout = Duration::from_secs(cfg.timeout_seconds.max(MIN_TIMEOUT_SECONDS));
    let notify_resets = cfg.notify_weekly_reset;
    thread::spawn(move || {
        let res = providers::probe_all(&enabled, timeout);
        if let Ok(ref snap) = res
            && let Ok(cache_path) = cache::default_cache_path()
        {
            let _ = notify::save_and_notify(&cache_path, snap, notify_resets);
        }
        let _ = tx.send(res);
    });
    rx
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderId, QuotaReport, QuotaWindow};
    use chrono::{TimeZone, Utc};

    fn make_snapshot(reports: Vec<QuotaReport>) -> QuotaSnapshot {
        QuotaSnapshot {
            generated_at: Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap(),
            reports,
        }
    }

    #[test]
    fn tray_status_thresholds() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();

        let idle = make_snapshot(Vec::new());
        assert_eq!(tray_status(&idle), TrayStatus::Idle);

        let ok = make_snapshot(vec![QuotaReport {
            provider: ProviderId::Claude,
            installed: true,
            windows: vec![QuotaWindow::from_used("5h", 49.9, None, None)],
            fetched_at: now,
            error: None,
        }]);
        assert_eq!(tray_status(&ok), TrayStatus::Ok);

        let warn = make_snapshot(vec![QuotaReport {
            provider: ProviderId::Claude,
            installed: true,
            windows: vec![QuotaWindow::from_used("5h", 50.0, None, None)],
            fetched_at: now,
            error: None,
        }]);
        assert_eq!(tray_status(&warn), TrayStatus::Warning);

        let crit = make_snapshot(vec![QuotaReport {
            provider: ProviderId::Claude,
            installed: true,
            windows: vec![
                QuotaWindow::from_used("5h", 20.0, None, None),
                QuotaWindow::from_used("wk", 80.0, None, None),
            ],
            fetched_at: now,
            error: None,
        }]);
        assert_eq!(tray_status(&crit), TrayStatus::Critical);
    }

    #[test]
    fn tray_summary_lines_formatting_and_empty_fallback() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();

        let empty = make_snapshot(vec![QuotaReport {
            provider: ProviderId::Gemini,
            installed: false,
            windows: Vec::new(),
            fetched_at: now,
            error: None,
        }]);
        assert_eq!(tray_summary_lines(&empty), vec!["No quota data yet"]);

        let populated = make_snapshot(vec![
            QuotaReport {
                provider: ProviderId::Claude,
                installed: true,
                windows: vec![
                    QuotaWindow::from_used("5h", 38.0, None, None),
                    QuotaWindow::from_used("wk", 53.0, None, None),
                ],
                fetched_at: now,
                error: None,
            },
            QuotaReport {
                provider: ProviderId::Codex,
                installed: true,
                windows: Vec::new(),
                fetched_at: now,
                error: Some("timed out".to_owned()),
            },
        ]);
        assert_eq!(
            tray_summary_lines(&populated),
            vec![
                "Claude: 5h 38% used · wk 53% used",
                "Codex: error (timed out)",
            ]
        );
    }

    #[test]
    fn tray_menu_entries_group_provider_and_colored_window_badges() {
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let snap = make_snapshot(vec![
            QuotaReport {
                provider: ProviderId::Claude,
                installed: true,
                windows: vec![
                    QuotaWindow::from_used("5h", 0.0, None, None),
                    QuotaWindow::from_used("weekly", 100.0, None, None),
                ],
                fetched_at: now,
                error: None,
            },
            QuotaReport {
                provider: ProviderId::Agy,
                installed: true,
                windows: vec![
                    QuotaWindow::from_used("5h", 50.0, None, None),
                    QuotaWindow::from_used("weekly", 15.0, None, None),
                ],
                fetched_at: now,
                error: None,
            },
        ]);

        assert_eq!(
            tray_menu_entries(&snap),
            vec![
                TrayMenuEntry {
                    label: "Claude".to_owned(),
                    icon: Some(TrayMenuIcon::Provider(ProviderId::Claude)),
                },
                TrayMenuEntry {
                    label: "\u{00A0}\u{00A0}\u{00A0}\u{00A0}0%".to_owned(),
                    icon: Some(TrayMenuIcon::WindowBadge(
                        WindowBadgeKind::FiveHour,
                        TrayStatus::Ok,
                    )),
                },
                TrayMenuEntry {
                    label: "\u{00A0}\u{00A0}100%".to_owned(),
                    icon: Some(TrayMenuIcon::WindowBadge(
                        WindowBadgeKind::Weekly,
                        TrayStatus::Critical,
                    )),
                },
                TrayMenuEntry {
                    label: "Antigravity".to_owned(),
                    icon: Some(TrayMenuIcon::Provider(ProviderId::Agy)),
                },
                TrayMenuEntry {
                    label: "\u{00A0}\u{00A0}\u{00A0}50%".to_owned(),
                    icon: Some(TrayMenuIcon::WindowBadge(
                        WindowBadgeKind::FiveHour,
                        TrayStatus::Warning,
                    )),
                },
                TrayMenuEntry {
                    label: "\u{00A0}\u{00A0}\u{00A0}15%".to_owned(),
                    icon: Some(TrayMenuIcon::WindowBadge(
                        WindowBadgeKind::Weekly,
                        TrayStatus::Ok,
                    )),
                },
            ]
        );
    }
}
