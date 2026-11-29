//! PTY-based CLI probing with virtual terminal rendering.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const PTY_ROWS: u16 = 40;
const PTY_COLS: u16 = 120;
const INITIAL_WAIT_CAP: Duration = Duration::from_secs(5);
const READY_SETTLE_DELAY: Duration = Duration::from_millis(300);
const COMPLETE_DRAIN_DELAY: Duration = Duration::from_millis(400);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const EXIT_SEQUENCE_GAP: Duration = Duration::from_millis(100);

/// Returns the sandbox working directory (`%LOCALAPPDATA%\hmtl\sandbox` on
/// Windows, `$XDG_CACHE_HOME/hmtl/sandbox` or `$HOME/.cache/hmtl/sandbox` on
/// Unix), creating it if needed.
///
/// # Errors
///
/// Returns an error if no platform cache or home environment variable is set,
/// or if creating the directory fails.
pub fn sandbox_dir() -> Result<PathBuf> {
    let dir = crate::config::cache_base_dir()?
        .join("hmtl")
        .join("sandbox");
    fs::create_dir_all(&dir)
        .with_context(|| format!("creating sandbox directory {}", dir.display()))?;
    Ok(dir)
}

pub(crate) fn prepare_pty_program(
    program: &Path,
    args: &[String],
    is_windows: bool,
) -> (PathBuf, Vec<String>) {
    if is_windows && let Some(ext) = program.extension().and_then(|e| e.to_str()) {
        if ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat") {
            let mut wrapped = Vec::with_capacity(args.len() + 2);
            wrapped.push("/C".to_owned());
            wrapped.push(program.to_string_lossy().into_owned());
            wrapped.extend(args.iter().cloned());
            return (PathBuf::from("cmd.exe"), wrapped);
        }
        if ext.eq_ignore_ascii_case("ps1") {
            let mut wrapped = Vec::with_capacity(args.len() + 5);
            wrapped.push("-NoProfile".to_owned());
            wrapped.push("-ExecutionPolicy".to_owned());
            wrapped.push("Bypass".to_owned());
            wrapped.push("-File".to_owned());
            wrapped.push(program.to_string_lossy().into_owned());
            wrapped.extend(args.iter().cloned());
            return (PathBuf::from("powershell.exe"), wrapped);
        }
    }
    (program.to_path_buf(), args.to_vec())
}

/// Command specification for probing an interactive CLI in a PTY.
#[derive(Debug, Clone)]
pub struct PtyCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env_remove: Vec<String>,
    pub env_set: Vec<(String, String)>,
    pub trigger_command: String,
    pub exit_sequences: Vec<String>,
    pub settle_delay: Duration,
    pub ready_markers: Vec<String>,
    pub auto_confirm: Option<(String, String)>,
}

/// Captured terminal screen lines, timeout status, and byte count from [`run_pty_probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyProbeResult {
    pub screen_lines: Vec<String>,
    pub timed_out: bool,
    pub bytes_received: usize,
}

/// Returns `true` when `bytes` contains an ANSI Device Status Report (`ESC [ 6 n`) query.
#[must_use]
pub(crate) fn contains_dsr_query(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|w| w == b"\x1b[6n")
}

/// Extracts the rendered grid rows from a `vt100::Screen`, trimming trailing whitespace.
#[must_use]
pub fn extract_screen_lines(screen: &vt100::Screen) -> Vec<String> {
    let (_, cols) = screen.size();
    screen
        .rows(0, cols)
        .map(|row| row.trim_end().to_owned())
        .collect()
}

/// Spawns `cmd` in a `120x40` PTY, sends `trigger_command`, and polls until
/// `is_complete` returns `true` or `timeout` expires.
///
/// # Errors
///
/// Returns an error if opening the PTY, spawning the child process, or writing
/// the trigger command fails.
pub fn run_pty_probe(
    cmd: &PtyCommand,
    cwd: &Path,
    timeout: Duration,
    is_complete: impl Fn(&[String]) -> bool,
) -> Result<PtyProbeResult> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: PTY_ROWS,
            cols: PTY_COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("opening PTY")?;

    let (program, args) = prepare_pty_program(&cmd.program, &cmd.args, cfg!(target_os = "windows"));
    let mut builder = CommandBuilder::new(&program);
    builder.args(&args);
    builder.cwd(cwd);
    builder.env("TERM", "xterm-256color");
    for key in &cmd.env_remove {
        builder.env_remove(key);
    }
    for (key, value) in &cmd.env_set {
        builder.env(key, value);
    }

    let mut child = pair
        .slave
        .spawn_command(builder)
        .with_context(|| format!("spawning {} in PTY", cmd.program.display()))?;
    drop(pair.slave);

    let mut reader = pair
        .master
        .try_clone_reader()
        .context("cloning PTY reader")?;
    let mut writer = pair.master.take_writer().context("taking PTY writer")?;

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let reader_handle = thread::spawn(move || {
        let mut buf = [0_u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut parser = vt100::Parser::new(PTY_ROWS, PTY_COLS, 0);
    let overall_deadline = Instant::now() + timeout;
    let initial_deadline = (Instant::now() + INITIAL_WAIT_CAP).min(overall_deadline);

    let mut first_output_at: Option<Instant> = None;
    let mut ready_seen_at: Option<Instant> = None;
    let mut initial_complete_at: Option<Instant> = None;
    let mut auto_confirmed = false;
    let mut finished_early = false;
    let mut eof = false;
    let mut bytes_received: usize = 0;

    while initial_complete_at.is_some() || Instant::now() < initial_deadline {
        let loop_deadline = match initial_complete_at {
            Some(done_at) => (done_at + READY_SETTLE_DELAY).min(overall_deadline),
            None => initial_deadline,
        };
        let step = remaining_step(loop_deadline, POLL_INTERVAL);
        let (status, chunk_bytes, saw_dsr) = drain_or_wait(&rx, &mut parser, step);
        bytes_received += chunk_bytes;
        if saw_dsr && !matches!(status, DrainStatus::Disconnected) {
            let _ = writer.write_all(b"\x1b[1;1R");
            let _ = writer.flush();
        }
        match status {
            DrainStatus::Data => {
                let now = Instant::now();
                if first_output_at.is_none() {
                    first_output_at = Some(now);
                }
            }
            DrainStatus::Timeout => {}
            DrainStatus::Disconnected => {
                eof = true;
                finished_early = initial_complete_at.is_some();
                break;
            }
        }

        let now = Instant::now();
        let lines = extract_screen_lines(parser.screen());

        if !auto_confirmed
            && let Some((marker, response)) = &cmd.auto_confirm
            && has_case_insensitive_marker(&lines, marker)
        {
            let _ = writer.write_all(response.as_bytes());
            let _ = writer.flush();
            auto_confirmed = true;
            ready_seen_at = None;
        }

        if initial_complete_at.is_none() && is_complete(&lines) {
            initial_complete_at = Some(now);
        }

        if let Some(done_at) = initial_complete_at {
            if now.duration_since(done_at) >= READY_SETTLE_DELAY || now >= overall_deadline {
                finished_early = true;
                break;
            }
            continue;
        }

        if !cmd.ready_markers.is_empty() {
            if has_ready_marker(&lines, &cmd.ready_markers) {
                let seen_at = *ready_seen_at.get_or_insert(now);
                if now.duration_since(seen_at) >= READY_SETTLE_DELAY {
                    break;
                }
            }
        } else if let Some(first_at) = first_output_at
            && now.duration_since(first_at) >= cmd.settle_delay
        {
            break;
        }
    }

    if !eof && !finished_early && !cmd.trigger_command.is_empty() {
        if let Some(body) = cmd.trigger_command.strip_suffix('\r')
            && !body.is_empty()
        {
            let _ = writer.write_all(body.as_bytes());
            let _ = writer.flush();
            thread::sleep(Duration::from_millis(150));
            let _ = writer.write_all(b"\r");
        } else {
            let _ = writer.write_all(cmd.trigger_command.as_bytes());
        }
        let _ = writer.flush();
    }

    let mut complete_at: Option<Instant> = None;
    let mut timed_out = false;
    let mut screen_lines = extract_screen_lines(parser.screen());

    if !eof && !finished_early {
        loop {
            let now = Instant::now();
            if let Some(done_at) = complete_at {
                if now.duration_since(done_at) >= COMPLETE_DRAIN_DELAY || now >= overall_deadline {
                    break;
                }
            } else if now >= overall_deadline {
                timed_out = true;
                break;
            }

            let target = match complete_at {
                Some(done_at) => (done_at + COMPLETE_DRAIN_DELAY).min(overall_deadline),
                None => overall_deadline,
            };
            let step = remaining_step(target, POLL_INTERVAL);

            let (status, chunk_bytes, saw_dsr) = drain_or_wait(&rx, &mut parser, step);
            bytes_received += chunk_bytes;
            if saw_dsr && !matches!(status, DrainStatus::Disconnected) {
                let _ = writer.write_all(b"\x1b[1;1R");
                let _ = writer.flush();
            }
            match status {
                DrainStatus::Data | DrainStatus::Timeout => {
                    screen_lines = extract_screen_lines(parser.screen());
                    if complete_at.is_none() && is_complete(&screen_lines) {
                        complete_at = Some(Instant::now());
                    }
                }
                DrainStatus::Disconnected => {
                    screen_lines = extract_screen_lines(parser.screen());
                    break;
                }
            }
        }
    }

    if matches!(child.try_wait(), Ok(None)) {
        for seq in &cmd.exit_sequences {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            if writer.write_all(seq.as_bytes()).is_err() {
                break;
            }
            let _ = writer.flush();
            thread::sleep(EXIT_SEQUENCE_GAP);
        }
    }

    drop(writer);
    drop(pair.master);

    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
    }
    let _ = child.wait();
    let _ = reader_handle.join();

    Ok(PtyProbeResult {
        screen_lines,
        timed_out,
        bytes_received,
    })
}

enum DrainStatus {
    Data,
    Timeout,
    Disconnected,
}

fn drain_or_wait(
    rx: &mpsc::Receiver<Vec<u8>>,
    parser: &mut vt100::Parser,
    wait: Duration,
) -> (DrainStatus, usize, bool) {
    let mut total_bytes = 0;
    let mut saw_dsr = false;

    match rx.recv_timeout(wait) {
        Ok(chunk) => {
            total_bytes += chunk.len();
            saw_dsr |= contains_dsr_query(&chunk);
            parser.process(&chunk);
        }
        Err(RecvTimeoutError::Timeout) => return (DrainStatus::Timeout, 0, false),
        Err(RecvTimeoutError::Disconnected) => return (DrainStatus::Disconnected, 0, false),
    }

    loop {
        match rx.try_recv() {
            Ok(chunk) => {
                total_bytes += chunk.len();
                saw_dsr |= contains_dsr_query(&chunk);
                parser.process(&chunk);
            }
            Err(mpsc::TryRecvError::Empty) => return (DrainStatus::Data, total_bytes, saw_dsr),
            Err(mpsc::TryRecvError::Disconnected) => {
                return (DrainStatus::Disconnected, total_bytes, saw_dsr);
            }
        }
    }
}

fn remaining_step(deadline: Instant, max_step: Duration) -> Duration {
    let now = Instant::now();
    if deadline <= now {
        Duration::from_millis(1)
    } else {
        (deadline - now).min(max_step)
    }
}

fn has_ready_marker(lines: &[String], markers: &[String]) -> bool {
    lines.iter().any(|line| {
        markers
            .iter()
            .any(|marker| !marker.is_empty() && line.contains(marker.as_str()))
    })
}

fn has_case_insensitive_marker(lines: &[String], marker: &str) -> bool {
    if marker.is_empty() {
        return false;
    }
    let needle = marker.to_ascii_lowercase();
    lines
        .iter()
        .any(|line| line.to_ascii_lowercase().contains(&needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_screen_lines_strips_ansi_and_trailing_spaces() {
        let mut parser = vt100::Parser::new(PTY_ROWS, PTY_COLS, 0);
        parser.process(b"\x1b[1;32mCurrent session\x1b[0m   \r\n42% used   \r\n");

        let lines = extract_screen_lines(parser.screen());
        assert_eq!(lines.len(), usize::from(PTY_ROWS));
        assert_eq!(lines[0], "Current session");
        assert_eq!(lines[1], "42% used");
        assert_eq!(lines[2], "");
    }

    #[cfg(unix)]
    #[test]
    fn pty_probe_smoke_test_with_shell() {
        let temp = tempfile::tempdir().expect("create tempdir");
        let cmd = PtyCommand {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".to_owned(),
                "printf 'ready> '; read line; printf 'used 42%%\\n'; exit 0".to_owned(),
            ],
            env_remove: Vec::new(),
            env_set: Vec::new(),
            trigger_command: "go\r".to_owned(),
            exit_sequences: vec!["\x03".to_owned(), "\x04".to_owned()],
            settle_delay: Duration::from_millis(100),
            ready_markers: vec!["ready>".to_owned()],
            auto_confirm: None,
        };

        let result = run_pty_probe(&cmd, temp.path(), Duration::from_secs(5), |lines| {
            lines.iter().any(|line| line.contains("used 42%"))
        })
        .expect("pty probe should succeed");

        assert!(!result.timed_out, "probe should not time out");
        assert!(
            result.bytes_received > 0,
            "expected non-zero bytes received"
        );
        assert!(
            result
                .screen_lines
                .iter()
                .any(|line| line.contains("used 42%")),
            "expected 'used 42%' in screen lines: {:?}",
            result.screen_lines
        );
    }

    #[test]
    fn contains_dsr_query_detects_escape_sequence() {
        assert!(!contains_dsr_query(b""));
        assert!(!contains_dsr_query(b"\x1b[5nhello\x1b[2J"));
        assert!(contains_dsr_query(b"\x1b[6n"));
        assert!(contains_dsr_query(b"prefix\x1b[6nsuffix"));
    }

    #[test]
    fn prepare_pty_program_wraps_windows_scripts_and_passes_through_others() {
        let args = vec!["--flag".to_owned(), "val".to_owned()];

        let (prog, out_args) = prepare_pty_program(Path::new(r"C:\npm\claude.CMD"), &args, true);
        assert_eq!(prog, PathBuf::from("cmd.exe"));
        assert_eq!(out_args, vec!["/C", r"C:\npm\claude.CMD", "--flag", "val"]);

        let (prog, out_args) = prepare_pty_program(Path::new(r"C:\bin\tool.bat"), &args, true);
        assert_eq!(prog, PathBuf::from("cmd.exe"));
        assert_eq!(out_args, vec!["/C", r"C:\bin\tool.bat", "--flag", "val"]);

        let (prog, out_args) = prepare_pty_program(Path::new(r"C:\bin\tool.PS1"), &args, true);
        assert_eq!(prog, PathBuf::from("powershell.exe"));
        assert_eq!(
            out_args,
            vec![
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                r"C:\bin\tool.PS1",
                "--flag",
                "val"
            ]
        );

        let (prog, out_args) = prepare_pty_program(Path::new(r"C:\bin\claude.exe"), &args, true);
        assert_eq!(prog, PathBuf::from(r"C:\bin\claude.exe"));
        assert_eq!(out_args, args);

        let (prog, out_args) = prepare_pty_program(Path::new("/usr/bin/claude.cmd"), &args, false);
        assert_eq!(prog, PathBuf::from("/usr/bin/claude.cmd"));
        assert_eq!(out_args, args);
    }
}
