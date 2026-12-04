# Changelog

## [Unreleased]

## [0.4.0] — 2026-12-03

### Added
- Desktop notification when a provider's weekly quota resets (toggle in Settings)

## [0.3.0] — 2026-12-01

### Changed
- System tray menu now groups each installed provider with its brand icon (Claude starburst, Antigravity 4-color arch, OpenCode mark, OpenAI blossom, Gemini sparkle) and indented per-window rows using color-coded `5h` / `Wk` / `1d` badge icons instead of a single clipped text line

### Fixed
- Linux Waybar/GTK (`libdbusmenu-gtk`) tray menu dropping `icon-data` and leading spaces when quota percentages update on refresh

## [0.2.2] — 2026-11-29

### Added
- Automatic probe failure diagnostic logging to `probe-debug-<provider>.log` in the cache directory (`%LOCALAPPDATA%\hmtl\` on Windows, `$XDG_CACHE_HOME/hmtl/` on Unix), cleaned up automatically on subsequent successful probes

### Fixed
- Windows ConPTY probes hanging on CLI agents that emit ANSI Device Status Report (`\x1b[6n`) cursor-position queries by replying with `\x1b[1;1R`

## [0.2.1] — 2026-11-29

### Fixed
- Antigravity (`agy`) quota probing on Windows and installs without a custom compact statusline: trigger `/quota`, parse the native `Models & Quota` layout (`GEMINI MODELS`, `CLAUDE AND GPT MODELS`, weekly/5h progress bars), and capture `Refreshes in ...` reset strings

## [0.2.0] — 2026-11-29

### Added
- Windows support: `%APPDATA%` / `%LOCALAPPDATA%` / `%USERPROFILE%` path resolution, ConPTY `.cmd`/`.bat`/`.ps1` wrapper execution, and Windows CLI agent binary probing (`%USERPROFILE%\.local\bin`, `%APPDATA%\npm`, `%USERPROFILE%\.bun\bin`, `%LOCALAPPDATA%\Programs\<name>`, `%USERPROFILE%\scoop\shims`, `%USERPROFILE%\.cargo\bin`)
- Windows GUI subsystem (`windows_subsystem = "windows"`) with parent-console attachment for CLI modes (`--cli`, `--json`, `--waybar`)
- Windows system tray integration (`tray-icon`) with RGBA8 Lucide gauge icon, live tooltip/menu, and minimize-to-tray support
- Windows portable zip (`hmtl-<version>-x86_64-windows.zip`) CI build and Ed25519-verified in-place self-update with `.old` rollback cleanup

## [0.1.1] — 2026-11-28

### Fixed
- AppImage `.DirIcon` 256x256 PNG icon, AppStream metadata, and desktop entry categories

## [0.1.0] — 2026-11-27

### Added
- CLI argument parsing (`--gui`, `--tray`, `--cli`, `--json`, `--waybar`, `--refresh`, `--config`, `-h`/`--help`, `-v`/`--version`)
- PTY `/usage` probing with `portable-pty` and `vt100` screen parsing for `claude`, `agy`, `opencode`, `codex`, and `gemini`
- Automatic session cleanup for ephemeral files created during probes
- TOML configuration (`~/.config/hmtl/config.toml`) and JSON snapshot cache (`~/.cache/hmtl/cache.json`)
- Terminal table, pretty JSON, and Waybar custom module formatters
- Desktop GUI (`eframe`/`egui`) titled `How Much Token Left` with per-agent quota cards, auto-refresh countdown, and settings panel with per-agent enable/disable filtering
- Linux `StatusNotifierItem` system tray integration (`How Much Token Left`) with Lucide gauge icon and `--tray` startup mode
- GitHub Actions release workflow building `tar.gz` and AppImage bundles with Ed25519 asset signatures
- Ed25519-verified in-app self-update with startup check, progress banner, and one-click restart
