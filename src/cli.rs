//! Command-line argument parsing for `hmtl`.

use std::ffi::OsString;
use std::path::PathBuf;

use thiserror::Error;

/// Output/execution mode selected via CLI flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunMode {
    #[default]
    Gui,
    Cli,
    Json,
    Waybar,
}

/// Parsed options for executing `hmtl`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunOptions {
    pub mode: RunMode,
    pub refresh: bool,
    pub start_in_tray: bool,
    pub config_path: Option<PathBuf>,
}

/// Top-level action requested by CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Help,
    Version,
    Run(RunOptions),
}

/// Errors produced when parsing CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    #[error("conflicting mode flags: {first} cannot be used with {second} (see --help)")]
    ConflictingModes {
        first: &'static str,
        second: &'static str,
    },
    #[error("missing value for --config (see --help)")]
    MissingConfigValue,
    #[error("empty path for --config (see --help)")]
    EmptyConfigValue,
    #[error("unknown option '{0}' (see --help)")]
    UnknownFlag(String),
    #[error("unexpected argument '{0}' (see --help)")]
    UnexpectedPositional(String),
    #[error("argument '{0}' is not valid UTF-8 (see --help)")]
    InvalidUtf8(String),
}

/// Parses arguments from `std::env::args_os()`.
///
/// # Errors
///
/// Returns [`CliError`] if flags conflict, values are missing, or unknown/positional
/// arguments are provided.
pub fn parse_from_env() -> Result<CliAction, CliError> {
    parse_args(std::env::args_os().skip(1))
}

/// Parses an iterator of OS arguments into a [`CliAction`].
///
/// # Errors
///
/// Returns [`CliError`] if flags conflict, values are missing, or unknown/positional
/// arguments are provided.
pub fn parse_args<I, T>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    let mut options = RunOptions::default();
    let mut selected_mode: Option<(RunMode, &'static str)> = None;
    let mut after_double_dash = false;

    while let Some(arg) = iter.next() {
        if after_double_dash {
            return Err(CliError::UnexpectedPositional(
                arg.to_string_lossy().into_owned(),
            ));
        }

        let Some(s) = arg.to_str() else {
            return Err(CliError::InvalidUtf8(arg.to_string_lossy().into_owned()));
        };

        match s {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-v" | "--version" => return Ok(CliAction::Version),
            "--" => after_double_dash = true,
            "--gui" => select_mode(&mut selected_mode, RunMode::Gui, "--gui")?,
            "--cli" => select_mode(&mut selected_mode, RunMode::Cli, "--cli")?,
            "--json" => select_mode(&mut selected_mode, RunMode::Json, "--json")?,
            "--waybar" => select_mode(&mut selected_mode, RunMode::Waybar, "--waybar")?,
            "--tray" => options.start_in_tray = true,
            "--refresh" => options.refresh = true,
            "--config" => {
                let value = iter.next().ok_or(CliError::MissingConfigValue)?;
                if value.is_empty() {
                    return Err(CliError::EmptyConfigValue);
                }
                options.config_path = Some(PathBuf::from(value));
            }
            _ if s.starts_with("--config=") => {
                let value = &s["--config=".len()..];
                if value.is_empty() {
                    return Err(CliError::EmptyConfigValue);
                }
                options.config_path = Some(PathBuf::from(value));
            }
            _ if s.starts_with('-') && s.len() > 1 => {
                return Err(CliError::UnknownFlag(s.to_owned()));
            }
            _ => {
                return Err(CliError::UnexpectedPositional(s.to_owned()));
            }
        }
    }

    if let Some((mode, flag)) = selected_mode {
        if options.start_in_tray && mode != RunMode::Gui {
            return Err(CliError::ConflictingModes {
                first: "--tray",
                second: flag,
            });
        }
        options.mode = mode;
    }

    Ok(CliAction::Run(options))
}

fn select_mode(
    selected: &mut Option<(RunMode, &'static str)>,
    mode: RunMode,
    flag: &'static str,
) -> Result<(), CliError> {
    if let Some((prev_mode, prev_flag)) = *selected
        && prev_mode != mode
    {
        return Err(CliError::ConflictingModes {
            first: prev_flag,
            second: flag,
        });
    }
    *selected = Some((mode, flag));
    Ok(())
}

/// Returns the CLI help text.
#[must_use]
pub fn help_text() -> &'static str {
    "\
hmtl — How Much Token Left

USAGE:
    hmtl [OPTIONS]

OPTIONS:
    --gui               Launch the desktop GUI (default)
    --tray              Start minimized to the system tray (GUI mode)
    --cli               Print an aligned quota table to stdout
    --json              Print the quota snapshot as pretty JSON
    --waybar            Print single-line Waybar custom module JSON
    --refresh           Bypass the cache and query providers fresh
    --config <PATH>     Use an alternate configuration file
    -h, --help          Print help information
    -v, --version       Print version information
"
}

/// Returns the CLI version string.
#[must_use]
pub fn version_text() -> String {
    format!("hmtl {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_gui_without_refresh() {
        let action = parse_args(Vec::<&str>::new()).expect("empty args should succeed");
        assert_eq!(
            action,
            CliAction::Run(RunOptions {
                mode: RunMode::Gui,
                refresh: false,
                start_in_tray: false,
                config_path: None,
            })
        );
    }

    #[test]
    fn help_and_version_flags() {
        assert_eq!(parse_args(["-h"]).unwrap(), CliAction::Help);
        assert_eq!(parse_args(["--help"]).unwrap(), CliAction::Help);
        assert_eq!(parse_args(["-v"]).unwrap(), CliAction::Version);
        assert_eq!(parse_args(["--version"]).unwrap(), CliAction::Version);
        assert!(help_text().contains("USAGE:"));
        assert!(help_text().contains("--tray"));
        assert!(version_text().starts_with("hmtl "));
    }

    #[test]
    fn modes_refresh_and_config_flags() {
        let action = parse_args(["--cli", "--refresh", "--config", "/tmp/custom.toml"])
            .expect("valid flags");
        assert_eq!(
            action,
            CliAction::Run(RunOptions {
                mode: RunMode::Cli,
                refresh: true,
                start_in_tray: false,
                config_path: Some(PathBuf::from("/tmp/custom.toml")),
            })
        );

        let eq_action = parse_args(["--json", "--config=/tmp/eq.toml"]).expect("valid = flag");
        assert_eq!(
            eq_action,
            CliAction::Run(RunOptions {
                mode: RunMode::Json,
                refresh: false,
                start_in_tray: false,
                config_path: Some(PathBuf::from("/tmp/eq.toml")),
            })
        );

        let waybar = parse_args(["--waybar"]).expect("waybar flag");
        assert_eq!(
            waybar,
            CliAction::Run(RunOptions {
                mode: RunMode::Waybar,
                refresh: false,
                start_in_tray: false,
                config_path: None,
            })
        );

        let tray = parse_args(["--tray", "--refresh"]).expect("tray flag");
        assert_eq!(
            tray,
            CliAction::Run(RunOptions {
                mode: RunMode::Gui,
                refresh: true,
                start_in_tray: true,
                config_path: None,
            })
        );
    }

    #[test]
    fn conflicting_modes_rejected() {
        let err = parse_args(["--cli", "--json"]).expect_err("conflict should fail");
        assert_eq!(
            err,
            CliError::ConflictingModes {
                first: "--cli",
                second: "--json",
            }
        );

        let tray_err = parse_args(["--tray", "--cli"]).expect_err("tray+cli should fail");
        assert_eq!(
            tray_err,
            CliError::ConflictingModes {
                first: "--tray",
                second: "--cli",
            }
        );
    }

    #[test]
    fn missing_or_empty_config_value_rejected() {
        assert_eq!(
            parse_args(["--config"]).unwrap_err(),
            CliError::MissingConfigValue
        );
        assert_eq!(
            parse_args(["--config", ""]).unwrap_err(),
            CliError::EmptyConfigValue
        );
        assert_eq!(
            parse_args(["--config="]).unwrap_err(),
            CliError::EmptyConfigValue
        );
    }

    #[test]
    fn unknown_flags_and_positional_args_rejected() {
        assert_eq!(
            parse_args(["--bogus"]).unwrap_err(),
            CliError::UnknownFlag("--bogus".to_owned())
        );
        assert_eq!(
            parse_args(["positional"]).unwrap_err(),
            CliError::UnexpectedPositional("positional".to_owned())
        );
        assert_eq!(
            parse_args(["-"]).unwrap_err(),
            CliError::UnexpectedPositional("-".to_owned())
        );
        assert_eq!(
            parse_args(["--", "--cli"]).unwrap_err(),
            CliError::UnexpectedPositional("--cli".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_non_utf8_flag_and_path_handling() {
        use std::os::unix::ffi::OsStringExt;

        let bad_flag = OsString::from_vec(vec![b'-', b'-', 0xff]);
        let err = parse_args([bad_flag]).expect_err("non-UTF-8 flag should fail");
        assert!(matches!(err, CliError::InvalidUtf8(_)));

        let raw_path = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]);
        let action =
            parse_args([OsString::from("--config"), raw_path.clone()]).expect("raw path ok");
        assert_eq!(
            action,
            CliAction::Run(RunOptions {
                mode: RunMode::Gui,
                refresh: false,
                start_in_tray: false,
                config_path: Some(PathBuf::from(raw_path)),
            })
        );
    }
}
