//! Binary entry point for `hmtl` ("How Much Token Left").

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod cache;
mod cli;
mod config;
mod format;
mod gui;
mod icons;
mod model;
mod notify;
mod providers;
mod pty_probe;
mod tray;
mod update;

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;

use crate::cli::{CliAction, RunMode, RunOptions};
use crate::config::Config;
use crate::format::ColorMode;
use crate::model::QuotaSnapshot;

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    {
        // SAFETY: AttachConsole with ATTACH_PARENT_PROCESS is safe to call once at
        // process startup; failures (e.g., when launched from Explorer) are ignored.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }

    update::clean_up_previous();

    let action = match cli::parse_from_env() {
        Ok(action) => action,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            print!("{}", cli::help_text());
            ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("{}", cli::version_text());
            ExitCode::SUCCESS
        }
        CliAction::Run(opts) => match run(opts) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("error: {err:#}");
                ExitCode::from(1)
            }
        },
    }
}

fn run(opts: RunOptions) -> Result<ExitCode> {
    let config_path = match &opts.config_path {
        Some(path) => path.clone(),
        None => config::default_config_path()?,
    };
    let cfg = Config::load(&config_path)?;

    match opts.mode {
        RunMode::Cli => {
            let snapshot = load_or_probe_snapshot(&opts, &cfg)?;
            let color = if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
            {
                ColorMode::Always
            } else {
                ColorMode::Never
            };
            println!("{}", format::format_cli(&snapshot, color));
            Ok(ExitCode::SUCCESS)
        }
        RunMode::Json => {
            let snapshot = load_or_probe_snapshot(&opts, &cfg)?;
            println!("{}", format::format_json(&snapshot)?);
            Ok(ExitCode::SUCCESS)
        }
        RunMode::Waybar => {
            let snapshot = load_or_probe_snapshot(&opts, &cfg)?;
            println!("{}", format::format_waybar(&snapshot)?);
            Ok(ExitCode::SUCCESS)
        }
        RunMode::Gui => {
            let now = Utc::now();
            let cache_path = cache::default_cache_path()?;
            let cached = cache::load(&cache_path)?;
            let trigger_initial_refresh = opts.refresh
                || cached.as_ref().is_none_or(|snap| {
                    !cache::is_fresh(snap, now, cfg.refresh_seconds)
                        || !snap.covers_providers(&cfg.enabled_providers)
                });
            let initial_snapshot = cached.unwrap_or_else(|| QuotaSnapshot {
                generated_at: now,
                reports: Vec::new(),
            });

            if std::env::var_os(gui::GUI_CHILD_ENV).is_some() {
                match gui::run_gui(cfg, config_path, initial_snapshot, trigger_initial_refresh)? {
                    gui::GuiExit::QuitAll => Ok(ExitCode::from(gui::EXIT_QUIT_ALL)),
                    gui::GuiExit::RestartAfterUpdate => {
                        Ok(ExitCode::from(gui::EXIT_RESTART_UPDATE))
                    }
                    gui::GuiExit::CloseWindow => Ok(ExitCode::SUCCESS),
                }
            } else if tray::run_tray_host(
                cfg.clone(),
                config_path.clone(),
                opts.config_path.clone(),
                initial_snapshot.clone(),
                opts.start_in_tray,
                trigger_initial_refresh,
            )? {
                Ok(ExitCode::SUCCESS)
            } else {
                if gui::run_gui(cfg, config_path, initial_snapshot, trigger_initial_refresh)?
                    == gui::GuiExit::RestartAfterUpdate
                {
                    update::relaunch(&update::install_kind())?;
                }
                Ok(ExitCode::SUCCESS)
            }
        }
    }
}

fn load_or_probe_snapshot(opts: &RunOptions, cfg: &Config) -> Result<QuotaSnapshot> {
    let now = Utc::now();
    let cache_path = cache::default_cache_path()?;
    if !opts.refresh
        && let Some(cached) = cache::load(&cache_path)?
        && cache::is_fresh(&cached, now, cfg.refresh_seconds)
        && cached.covers_providers(&cfg.enabled_providers)
    {
        return Ok(cached.filtered(&cfg.enabled_providers));
    }

    let snapshot = providers::probe_all(
        &cfg.enabled_providers,
        Duration::from_secs(cfg.timeout_seconds),
    )?;
    let notify = opts.mode == RunMode::Waybar && cfg.notify_weekly_reset;
    if let Err(err) = notify::save_and_notify(&cache_path, &snapshot, notify) {
        eprintln!("warning: failed to save cache: {err:#}");
    }
    Ok(snapshot)
}
