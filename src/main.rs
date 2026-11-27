//! Binary entry point for `hmtl` ("How Much Token Left").

mod cache;
mod cli;
mod config;
mod format;
mod model;

use std::io::IsTerminal;
use std::process::ExitCode;

use anyhow::Result;
use chrono::Utc;

use crate::cli::{CliAction, RunMode, RunOptions};
use crate::config::Config;
use crate::format::ColorMode;
use crate::model::QuotaSnapshot;

fn main() -> ExitCode {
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
    let cfg = match &opts.config_path {
        Some(path) => Config::load(path)?,
        None => Config::load(&config::default_config_path()?)?,
    };

    let snapshot = load_or_empty_snapshot(&opts, cfg.refresh_seconds)?;

    match opts.mode {
        RunMode::Cli => {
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
            println!("{}", format::format_json(&snapshot)?);
            Ok(ExitCode::SUCCESS)
        }
        RunMode::Waybar => {
            println!("{}", format::format_waybar(&snapshot)?);
            Ok(ExitCode::SUCCESS)
        }
        RunMode::Gui => {
            eprintln!("GUI mode is planned for Phase 3; use --cli, --json, or --waybar.");
            Ok(ExitCode::from(1))
        }
    }
}

fn load_or_empty_snapshot(opts: &RunOptions, refresh_seconds: u64) -> Result<QuotaSnapshot> {
    let now = Utc::now();
    if !opts.refresh {
        let cache_path = cache::default_cache_path()?;
        if let Some(cached) = cache::load(&cache_path)?
            && cache::is_fresh(&cached, now, refresh_seconds)
        {
            return Ok(cached);
        }
    }

    Ok(QuotaSnapshot {
        generated_at: now,
        reports: Vec::new(),
    })
}
