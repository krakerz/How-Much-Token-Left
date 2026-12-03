//! Desktop GUI (`eframe` / `egui`) with background probing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, RichText, ThemePreference, Vec2, ViewportBuilder};

use crate::cache;
use crate::config::{Config, MIN_REFRESH_SECONDS, MIN_TIMEOUT_SECONDS, Theme};
use crate::icons;
use crate::model::{ProviderId, QuotaReport, QuotaSnapshot};
use crate::notify;
use crate::providers;
use crate::update::{self, InstallKind, Progress, UpdateInfo};

/// Environment variable set when `hmtl` is launched as a child GUI window by the tray host.
pub const GUI_CHILD_ENV: &str = "HMTL_GUI_CHILD";

/// Exit code returned by the child GUI process when the user explicitly requests "Quit" (quit all).
pub const EXIT_QUIT_ALL: u8 = 42;
/// Exit code returned by the child GUI process when restarting after an in-app update.
pub const EXIT_RESTART_UPDATE: u8 = 43;

const EXIT_CODE_CLOSE: u8 = 0;
const EXIT_CODE_QUIT_ALL: u8 = 1;
const EXIT_CODE_RESTART_UPDATE: u8 = 2;

/// Outcome of running the `eframe` GUI window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiExit {
    CloseWindow,
    QuitAll,
    RestartAfterUpdate,
}

const COLOR_OK: Color32 = Color32::from_rgb(34, 197, 94);
const COLOR_WARN: Color32 = Color32::from_rgb(245, 158, 11);
const COLOR_CRIT: Color32 = Color32::from_rgb(239, 68, 68);
const COLOR_IDLE: Color32 = Color32::from_rgb(156, 163, 175);

/// Launches the `eframe` desktop GUI and blocks until the window closes.
///
/// # Errors
///
/// Returns an error if `eframe` fails to initialize or run the native window.
pub fn run_gui(
    cfg: Config,
    config_path: PathBuf,
    initial_snapshot: QuotaSnapshot,
    trigger_initial_refresh: bool,
) -> Result<GuiExit> {
    let exit_reason = Arc::new(AtomicU8::new(EXIT_CODE_CLOSE));
    let exit_reason_app = Arc::clone(&exit_reason);

    let native_options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([420.0, 520.0])
            .with_min_inner_size([360.0, 380.0])
            .with_title("How Much Token Left"),
        ..Default::default()
    };

    eframe::run_native(
        "hmtl",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(HmtlApp::new(
                cc,
                cfg,
                config_path,
                initial_snapshot,
                trigger_initial_refresh,
                exit_reason_app,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("running GUI: {err}"))?;

    match exit_reason.load(Ordering::Relaxed) {
        EXIT_CODE_QUIT_ALL => Ok(GuiExit::QuitAll),
        EXIT_CODE_RESTART_UPDATE => Ok(GuiExit::RestartAfterUpdate),
        _ => Ok(GuiExit::CloseWindow),
    }
}

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading {
        info: UpdateInfo,
        progress: Arc<Progress>,
    },
    ReadyToRestart(String),
    Failed(String),
}

struct HmtlApp {
    cfg: Config,
    config_path: PathBuf,
    snapshot: QuotaSnapshot,
    refresh_rx: Option<mpsc::Receiver<Result<QuotaSnapshot>>>,
    next_refresh_at: Instant,
    show_settings: bool,
    exit_reason: Arc<AtomicU8>,
    cache_path: Option<PathBuf>,
    last_cache_mtime: Option<SystemTime>,
    last_cache_check_at: Instant,
    last_error: Option<String>,
    status_notice: Option<String>,
    install_kind: InstallKind,
    update_state: UpdateState,
    update_banner_dismissed: bool,
    update_check_rx: Option<mpsc::Receiver<(bool, Result<Option<UpdateInfo>>)>>,
    update_apply_rx: Option<mpsc::Receiver<Result<String>>>,
    last_failed_info: Option<UpdateInfo>,
}

impl HmtlApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: Config,
        config_path: PathBuf,
        initial_snapshot: QuotaSnapshot,
        trigger_initial_refresh: bool,
        exit_reason: Arc<AtomicU8>,
    ) -> Self {
        apply_theme(&cc.egui_ctx, cfg.theme);

        let refresh_secs = cfg.refresh_seconds.max(MIN_REFRESH_SECONDS);
        let cache_path = cache::default_cache_path().ok();
        let last_cache_mtime = cache_path.as_deref().and_then(file_mtime);
        let install_kind = update::install_kind();
        let check_at_startup = cfg.check_updates && install_kind != InstallKind::Source;
        let mut app = Self {
            cfg,
            config_path,
            snapshot: initial_snapshot,
            refresh_rx: None,
            next_refresh_at: Instant::now() + Duration::from_secs(refresh_secs),
            show_settings: false,
            exit_reason,
            cache_path,
            last_cache_mtime,
            last_cache_check_at: Instant::now(),
            last_error: None,
            status_notice: None,
            install_kind,
            update_state: UpdateState::Idle,
            update_banner_dismissed: false,
            update_check_rx: None,
            update_apply_rx: None,
            last_failed_info: None,
        };

        if trigger_initial_refresh {
            app.start_refresh(&cc.egui_ctx);
        }
        if check_at_startup {
            app.start_update_check(&cc.egui_ctx, true);
        }

        app
    }

    fn start_refresh(&mut self, ctx: &egui::Context) {
        if self.refresh_rx.is_some() {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let enabled = self.cfg.enabled_providers.clone();
        let timeout = Duration::from_secs(self.cfg.timeout_seconds.max(MIN_TIMEOUT_SECONDS));
        let notify_resets = self.cfg.notify_weekly_reset;
        let repaint_ctx = ctx.clone();

        thread::spawn(move || {
            let res = providers::probe_all(&enabled, timeout);
            if let Ok(ref snap) = res
                && let Ok(cache_path) = cache::default_cache_path()
            {
                let _ = notify::save_and_notify(&cache_path, snap, notify_resets);
            }
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        });

        self.refresh_rx = Some(rx);
    }

    fn poll_refresh(&mut self) {
        let Some(rx) = &self.refresh_rx else {
            return;
        };

        match rx.try_recv() {
            Ok(Ok(snap)) => {
                self.refresh_rx = None;
                self.last_error = None;
                self.snapshot = snap;
                self.last_cache_mtime = self.cache_path.as_deref().and_then(file_mtime);
                self.next_refresh_at = Instant::now()
                    + Duration::from_secs(self.cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
            }
            Ok(Err(err)) => {
                self.refresh_rx = None;
                self.last_error = Some(format!("{err:#}"));
                self.next_refresh_at = Instant::now()
                    + Duration::from_secs(self.cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
            }
            Err(TryRecvError::Disconnected) => {
                self.refresh_rx = None;
                self.last_error = Some("background refresh worker terminated".to_owned());
                self.next_refresh_at = Instant::now()
                    + Duration::from_secs(self.cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn check_external_cache_update(&mut self) {
        if self.last_cache_check_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_cache_check_at = Instant::now();

        let Some(path) = &self.cache_path else {
            return;
        };
        let current_mtime = file_mtime(path);
        if current_mtime.is_some()
            && current_mtime != self.last_cache_mtime
            && let Ok(Some(snap)) = cache::load(path)
        {
            self.last_cache_mtime = current_mtime;
            self.snapshot = snap;
            self.next_refresh_at = Instant::now()
                + Duration::from_secs(self.cfg.refresh_seconds.max(MIN_REFRESH_SECONDS));
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
            let icon_color = ui.visuals().text_color();
            icons::paint_gauge(ui.painter(), icon_rect, icon_color);
            ui.label(RichText::new("How Much Token Left").strong().size(15.5));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let settings_resp = icon_button(ui, "Settings", icons::paint_settings);
                if settings_resp.clicked() {
                    self.show_settings = !self.show_settings;
                    self.status_notice = None;
                }

                let refreshing = self.refresh_rx.is_some();
                ui.add_enabled_ui(!refreshing, |ui| {
                    let refresh_resp = icon_button(ui, "Refresh now", icons::paint_refresh);
                    if refresh_resp.clicked() {
                        self.start_refresh(ctx);
                    }
                });

                let status_text = if refreshing {
                    "Refreshing...".to_owned()
                } else {
                    let remaining = self
                        .next_refresh_at
                        .saturating_duration_since(Instant::now());
                    format!("Next: {}", format_countdown(remaining))
                };
                ui.label(RichText::new(status_text).small().weak());
            });
        });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::group(ui.style())
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(RichText::new("Settings").strong());
                ui.add_space(4.0);

                egui::Grid::new("settings_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Refresh interval");
                        ui.add(
                            egui::DragValue::new(&mut self.cfg.refresh_seconds)
                                .range(MIN_REFRESH_SECONDS..=86_400)
                                .suffix(" s"),
                        );
                        ui.end_row();

                        ui.label("Probe timeout");
                        ui.add(
                            egui::DragValue::new(&mut self.cfg.timeout_seconds)
                                .range(MIN_TIMEOUT_SECONDS..=120)
                                .suffix(" s"),
                        );
                        ui.end_row();

                        ui.label("Theme");
                        ui.horizontal(|ui| {
                            for (theme, label) in [
                                (Theme::System, "System"),
                                (Theme::Dark, "Dark"),
                                (Theme::Light, "Light"),
                            ] {
                                if ui.radio_value(&mut self.cfg.theme, theme, label).changed() {
                                    apply_theme(ctx, self.cfg.theme);
                                }
                            }
                        });
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.label("Enabled agents");
                ui.label(
                    RichText::new("Only enabled agents are probed and shown")
                        .small()
                        .weak(),
                );
                ui.horizontal_wrapped(|ui| {
                    for provider in ProviderId::ALL {
                        let mut enabled = self.cfg.enabled_providers.contains(&provider);
                        if ui.checkbox(&mut enabled, provider.display_name()).changed() {
                            if enabled {
                                if !self.cfg.enabled_providers.contains(&provider) {
                                    self.cfg.enabled_providers.push(provider);
                                    self.cfg.enabled_providers.sort_by_key(|p| {
                                        ProviderId::ALL
                                            .iter()
                                            .position(|candidate| candidate == p)
                                            .unwrap_or(usize::MAX)
                                    });
                                }
                            } else {
                                self.cfg.enabled_providers.retain(|p| *p != provider);
                            }
                        }
                    }
                });

                ui.checkbox(&mut self.cfg.compact_mode, "Compact mode");
                ui.checkbox(&mut self.cfg.minimize_to_tray, "Minimize to tray on close");
                ui.checkbox(
                    &mut self.cfg.notify_weekly_reset,
                    "Notify when a weekly quota resets",
                );

                ui.add_space(6.0);
                ui.label(RichText::new("Updates").strong());
                ui.label(
                    RichText::new(format!(
                        "Version {} ({})",
                        update::current_version(),
                        self.install_kind.describe()
                    ))
                    .small()
                    .weak(),
                );
                ui.checkbox(&mut self.cfg.check_updates, "Check for updates at startup");
                ui.add_enabled_ui(self.install_kind != InstallKind::Source, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let busy = matches!(
                            self.update_state,
                            UpdateState::Checking | UpdateState::Downloading { .. }
                        );
                        if ui
                            .add_enabled(!busy, egui::Button::new("Check now"))
                            .clicked()
                        {
                            self.start_update_check(ctx, false);
                        }
                        match &self.update_state {
                            UpdateState::Idle => {}
                            UpdateState::Checking => {
                                ui.label(RichText::new("Checking...").small().weak());
                            }
                            UpdateState::UpToDate => {
                                ui.label(RichText::new("Up to date").small().weak());
                            }
                            UpdateState::Available(info) => {
                                let info = info.clone();
                                ui.label(
                                    RichText::new(format!("v{} available", info.version)).small(),
                                );
                                if ui.button("Update").clicked() {
                                    self.start_update_apply(ctx, info);
                                }
                            }
                            UpdateState::Downloading { progress, .. } => {
                                ui.label(
                                    RichText::new(format!(
                                        "Downloading... {}",
                                        progress.format_progress()
                                    ))
                                    .small()
                                    .weak(),
                                );
                            }
                            UpdateState::ReadyToRestart(version) => {
                                ui.label(
                                    RichText::new(format!("Updated to v{version}"))
                                        .small()
                                        .color(COLOR_OK),
                                );
                                if ui.button("Restart").clicked() {
                                    self.exit_reason
                                        .store(EXIT_CODE_RESTART_UPDATE, Ordering::Relaxed);
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            }
                            UpdateState::Failed(err) => {
                                ui.label(RichText::new(err).small().color(COLOR_CRIT));
                            }
                        }
                    });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.cfg.refresh_seconds =
                            self.cfg.refresh_seconds.max(MIN_REFRESH_SECONDS);
                        self.cfg.timeout_seconds =
                            self.cfg.timeout_seconds.max(MIN_TIMEOUT_SECONDS);
                        match self.cfg.save(&self.config_path) {
                            Ok(()) => {
                                self.status_notice = Some("Settings saved".to_owned());
                                self.next_refresh_at =
                                    Instant::now() + Duration::from_secs(self.cfg.refresh_seconds);
                                if !self.snapshot.covers_providers(&self.cfg.enabled_providers) {
                                    self.start_refresh(ctx);
                                }
                            }
                            Err(err) => {
                                self.status_notice = Some(format!("Save failed: {err:#}"));
                            }
                        }
                    }
                    if ui.button("Quit").clicked() {
                        self.exit_reason
                            .store(EXIT_CODE_QUIT_ALL, Ordering::Relaxed);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if let Some(notice) = &self.status_notice {
                        ui.label(RichText::new(notice).small().weak());
                    }
                });
            });
        ui.add_space(8.0);
    }

    fn start_update_check(&mut self, ctx: &egui::Context, silent: bool) {
        if self.update_check_rx.is_some() || self.update_apply_rx.is_some() {
            return;
        }
        if !silent {
            self.update_state = UpdateState::Checking;
        }
        let (tx, rx) = mpsc::channel();
        let kind = self.install_kind.clone();
        let repaint_ctx = ctx.clone();

        thread::spawn(move || {
            let res = update::check(&kind);
            let _ = tx.send((silent, res));
            repaint_ctx.request_repaint();
        });

        self.update_check_rx = Some(rx);
    }

    fn start_update_apply(&mut self, ctx: &egui::Context, info: UpdateInfo) {
        if self.update_apply_rx.is_some() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.update_state = UpdateState::Downloading {
            info: info.clone(),
            progress: Arc::clone(&progress),
        };
        self.update_banner_dismissed = false;
        let (tx, rx) = mpsc::channel();
        let kind = self.install_kind.clone();
        let repaint_ctx = ctx.clone();

        thread::spawn(move || {
            let res = update::apply(&info, &kind, &progress).map(|()| info.version);
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        });

        self.update_apply_rx = Some(rx);
    }

    fn poll_update(&mut self) {
        if let Some(rx) = &self.update_check_rx {
            match rx.try_recv() {
                Ok((_, Ok(Some(info)))) => {
                    self.update_check_rx = None;
                    self.last_failed_info = None;
                    self.update_banner_dismissed = false;
                    self.update_state = UpdateState::Available(info);
                }
                Ok((silent, Ok(None))) => {
                    self.update_check_rx = None;
                    if !silent {
                        self.update_state = UpdateState::UpToDate;
                    }
                }
                Ok((silent, Err(err))) => {
                    self.update_check_rx = None;
                    if !silent {
                        self.last_failed_info = None;
                        self.update_banner_dismissed = false;
                        self.update_state = UpdateState::Failed(format!("{err:#}"));
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.update_check_rx = None;
                    if matches!(self.update_state, UpdateState::Checking) {
                        self.last_failed_info = None;
                        self.update_banner_dismissed = false;
                        self.update_state =
                            UpdateState::Failed("update check worker terminated".to_owned());
                    }
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.update_apply_rx {
            match rx.try_recv() {
                Ok(Ok(version)) => {
                    self.update_apply_rx = None;
                    self.last_failed_info = None;
                    self.update_banner_dismissed = false;
                    self.update_state = UpdateState::ReadyToRestart(version);
                }
                Ok(Err(err)) => {
                    self.update_apply_rx = None;
                    self.last_failed_info = match &self.update_state {
                        UpdateState::Downloading { info, .. } => Some(info.clone()),
                        _ => None,
                    };
                    self.update_banner_dismissed = false;
                    self.update_state = UpdateState::Failed(format!("{err:#}"));
                }
                Err(TryRecvError::Disconnected) => {
                    self.update_apply_rx = None;
                    self.last_failed_info = match &self.update_state {
                        UpdateState::Downloading { info, .. } => Some(info.clone()),
                        _ => None,
                    };
                    self.update_banner_dismissed = false;
                    self.update_state =
                        UpdateState::Failed("update download worker terminated".to_owned());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn render_update_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.update_banner_dismissed {
            return;
        }
        let show = matches!(
            self.update_state,
            UpdateState::Available(_)
                | UpdateState::Downloading { .. }
                | UpdateState::ReadyToRestart(_)
                | UpdateState::Failed(_)
        );
        if !show {
            return;
        }

        egui::Frame::group(ui.style())
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &self.update_state {
                    UpdateState::Available(info) => {
                        let info = info.clone();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Update v{} available", info.version)));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Dismiss").clicked() {
                                        self.update_banner_dismissed = true;
                                    }
                                    if ui.button("Update").clicked() {
                                        self.start_update_apply(ctx, info);
                                    }
                                },
                            );
                        });
                    }
                    UpdateState::Downloading { info, progress } => {
                        ui.label(format!(
                            "Updating to v{}... {}",
                            info.version,
                            progress.format_progress()
                        ));
                        let frac = progress.fraction().unwrap_or(0.0);
                        ui.add(egui::ProgressBar::new(frac).desired_height(6.0));
                    }
                    UpdateState::ReadyToRestart(version) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Updated to v{version} — restart to apply"))
                                    .color(COLOR_OK),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Restart").clicked() {
                                        self.exit_reason
                                            .store(EXIT_CODE_RESTART_UPDATE, Ordering::Relaxed);
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                },
                            );
                        });
                    }
                    UpdateState::Failed(err) => {
                        let err_text = format!("Update failed: {err}");
                        let retry_info = self.last_failed_info.clone();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(err_text).color(COLOR_CRIT));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Dismiss").clicked() {
                                        self.update_banner_dismissed = true;
                                    }
                                    if ui.button("Retry").clicked() {
                                        if let Some(info) = retry_info {
                                            self.start_update_apply(ctx, info);
                                        } else {
                                            self.start_update_check(ctx, false);
                                        }
                                    }
                                },
                            );
                        });
                    }
                    UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate => {}
                }
            });
        ui.add_space(6.0);
    }

    fn render_provider_card(&self, ui: &mut egui::Ui, report: &QuotaReport, now: DateTime<Utc>) {
        let padding = if self.cfg.compact_mode { 6.0 } else { 10.0 };
        egui::Frame::group(ui.style())
            .corner_radius(8.0)
            .inner_margin(padding)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                ui.horizontal(|ui| {
                    let dot_color = report_status_color(report);
                    let (dot_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 4.5, dot_color);

                    ui.label(RichText::new(report.provider.display_name()).strong());

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let age = format_relative_age(report.fetched_at, now);
                        ui.label(RichText::new(age).small().weak());
                    });
                });

                if !self.cfg.compact_mode {
                    ui.add_space(4.0);
                }

                if report.windows.is_empty() && report.error.is_none() {
                    ui.label(RichText::new("No quota windows reported").small().weak());
                }

                for win in &report.windows {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&win.label).strong());
                        ui.label(format!(
                            "{:.0}% used ({:.0}% left)",
                            win.used_pct, win.remaining_pct
                        ));
                        if let Some(reset) = &win.reset_text {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new(reset).small().weak());
                                },
                            );
                        }
                    });

                    let bar = egui::ProgressBar::new((win.used_pct / 100.0).clamp(0.0, 1.0))
                        .fill(severity_color(win.used_pct))
                        .desired_height(if self.cfg.compact_mode { 6.0 } else { 8.0 });
                    ui.add(bar);

                    if !self.cfg.compact_mode {
                        ui.add_space(2.0);
                    }
                }

                if let Some(err) = &report.error {
                    ui.collapsing("Error details", |ui| {
                        ui.label(RichText::new(err).small().color(COLOR_CRIT));
                    });
                }
            });
    }
}

impl eframe::App for HmtlApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Q)) {
            self.exit_reason
                .store(EXIT_CODE_QUIT_ALL, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.poll_refresh();
        self.poll_update();
        self.check_external_cache_update();

        if matches!(self.update_state, UpdateState::Downloading { .. }) {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if Instant::now() >= self.next_refresh_at && self.refresh_rx.is_none() {
            self.start_refresh(ctx);
        }

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(10.0))
            .show(ctx, |ui| {
                self.render_header(ui, ctx);
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.render_update_banner(ui, ctx);

            if self.show_settings {
                self.render_settings(ui, ctx);
            }

            if let Some(err) = &self.last_error {
                ui.label(RichText::new(format!("Refresh error: {err}")).color(COLOR_CRIT));
                ui.add_space(6.0);
            }

            let now = Utc::now();
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut any_visible = false;
                for report in self
                    .snapshot
                    .reports
                    .iter()
                    .filter(|r| r.installed && self.cfg.enabled_providers.contains(&r.provider))
                {
                    any_visible = true;
                    self.render_provider_card(ui, report, now);
                    ui.add_space(if self.cfg.compact_mode { 6.0 } else { 8.0 });
                }

                if !any_visible {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        let msg = if self.cfg.enabled_providers.is_empty() {
                            "No agents enabled. Enable an agent in Settings."
                        } else if self.refresh_rx.is_some() {
                            "Probing installed coding agents..."
                        } else {
                            "No enabled coding agents with quota data."
                        };
                        ui.label(RichText::new(msg).weak());
                    });
                }
            });
        });
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn icon_button(
    ui: &mut egui::Ui,
    tooltip: &str,
    paint: fn(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let size = Vec2::splat(24.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, 4.0, visuals.bg_fill);
        }
        let icon_rect = rect.shrink(4.0);
        paint(ui.painter(), icon_rect, visuals.fg_stroke.color);
    }
    response.on_hover_text(tooltip)
}

fn apply_theme(ctx: &egui::Context, theme: Theme) {
    let pref = match theme {
        Theme::System => ThemePreference::System,
        Theme::Dark => ThemePreference::Dark,
        Theme::Light => ThemePreference::Light,
    };
    ctx.set_theme(pref);
}

fn report_status_color(report: &QuotaReport) -> Color32 {
    if report.error.is_some() {
        return COLOR_CRIT;
    }
    match report.max_used_pct() {
        Some(pct) => severity_color(pct),
        None => COLOR_IDLE,
    }
}

/// Returns the severity color for a used percentage: green `< 50%`, amber `50..80%`, red `>= 80%`.
#[must_use]
pub fn severity_color(used_pct: f32) -> Color32 {
    if used_pct >= 80.0 {
        COLOR_CRIT
    } else if used_pct >= 50.0 {
        COLOR_WARN
    } else {
        COLOR_OK
    }
}

/// Formats a countdown duration as `"Xm Ys"` or `"Xs"`.
#[must_use]
pub fn format_countdown(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

/// Formats a timestamp relative to `now` (`"just now"`, `"2m ago"`, `"1h ago"`, `"3d ago"`).
#[must_use]
pub fn format_relative_age(fetched_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - fetched_at).num_seconds().max(0);
    if secs < 60 {
        "just now".to_owned()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration as ChronoDuration, TimeZone};

    #[test]
    fn countdown_formatting() {
        assert_eq!(format_countdown(Duration::from_secs(0)), "0s");
        assert_eq!(format_countdown(Duration::from_secs(45)), "45s");
        assert_eq!(format_countdown(Duration::from_secs(60)), "1m 0s");
        assert_eq!(format_countdown(Duration::from_secs(252)), "4m 12s");
    }

    #[test]
    fn relative_age_formatting() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 12, 0, 0).unwrap();
        assert_eq!(
            format_relative_age(now - ChronoDuration::seconds(10), now),
            "just now"
        );
        assert_eq!(
            format_relative_age(now - ChronoDuration::seconds(120), now),
            "2m ago"
        );
        assert_eq!(
            format_relative_age(now - ChronoDuration::seconds(3600), now),
            "1h ago"
        );
        assert_eq!(
            format_relative_age(now - ChronoDuration::seconds(3 * 86_400), now),
            "3d ago"
        );
        assert_eq!(
            format_relative_age(now + ChronoDuration::seconds(10), now),
            "just now"
        );
    }

    #[test]
    fn severity_color_thresholds() {
        assert_eq!(severity_color(0.0), COLOR_OK);
        assert_eq!(severity_color(49.9), COLOR_OK);
        assert_eq!(severity_color(50.0), COLOR_WARN);
        assert_eq!(severity_color(79.9), COLOR_WARN);
        assert_eq!(severity_color(80.0), COLOR_CRIT);
        assert_eq!(severity_color(100.0), COLOR_CRIT);
    }
}
