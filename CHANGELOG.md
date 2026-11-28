# Changelog

## [Unreleased]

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
