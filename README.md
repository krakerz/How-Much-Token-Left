# hmtl

How Much Token Left — quota monitor for CLI coding agents.

## Description

`hmtl` monitors rate-limit and quota usage across local CLI coding agents without requiring API keys. It spawns each installed agent in an isolated pseudo-terminal, runs its `/usage` command, parses the rendered terminal output, cleans up ephemeral session files created during the probe, and presents the results in a desktop GUI, system tray, terminal table, JSON, or Waybar custom module.

## Features

- Zero-API-key PTY `/usage` probing for `claude`, `agy`, `opencode`, `codex`, and `gemini`
- Automatic detection of installed agents on `PATH` with parallel probing and configurable timeouts
- Automatic cleanup of ephemeral session directories created by probes
- Desktop GUI (`eframe`/`egui`) with per-agent cards, color-coded progress bars, countdown timer, and inline settings
- System tray integration (`StatusNotifierItem` on Linux, native tray icon on Windows) with status-tinted Lucide gauge icon, live quota tooltip/menu, and minimize-to-tray support
- CLI table (`--cli`), pretty JSON (`--json`), and single-line Waybar JSON (`--waybar`) output modes
- Desktop notification when a provider's weekly quota resets (Linux and Windows; toggle with `notify_weekly_reset`)
- Disk cache (`~/.cache/hmtl/cache.json` on Linux, `%LOCALAPPDATA%\hmtl\cache.json` on Windows) and TOML configuration (`~/.config/hmtl/config.toml` on Linux, `%APPDATA%\hmtl\config.toml` on Windows)

## Dependencies

### Runtime

- One or more supported CLI coding agents on `PATH` (`claude`, `agy`, `opencode`, `codex`, `gemini`)
- Linux desktop session with Wayland or X11 and OpenGL support for GUI mode
- A `StatusNotifierItem`-compatible tray host (e.g. Waybar, KDE Plasma, GNOME AppIndicator) for `--tray` and minimize-to-tray on Linux

### Build

- Rust toolchain supporting edition 2024 (`rustc` / `cargo` >= 1.85)
- System C linker and Wayland/X11/OpenGL runtime libraries as required by `eframe` on Linux

## Installation

### Prerequisites: install & sign in to CLI agents

`hmtl` reads quota directly from your local CLI coding agents (any agent not installed is skipped automatically, and you can toggle agents in **Settings**).

1. **Install the CLI tools** you want to monitor:
   - **Claude Code (`claude`):** Windows PowerShell `irm https://claude.ai/install.ps1 | iex` (or `winget install Anthropic.ClaudeCode`), Linux/macOS `curl -fsSL https://claude.ai/install.sh | bash`
   - **OpenAI Codex (`codex`):** `npm install -g @openai/codex` (or Windows PowerShell `irm https://chatgpt.com/codex/install.ps1 | iex`)
   - **Google Gemini CLI (`gemini`):** `npm install -g @google/gemini-cli` (requires Node.js 20+)
   - **OpenCode (`opencode`):** `npm install -g opencode-ai` (or installer from `https://opencode.ai`; reports local stats only, no plan quota %)
   - **Antigravity (`agy`):** Windows PowerShell `irm https://antigravity.google/cli/install.ps1 | iex` (or install Antigravity CLI for your OS)
2. **Sign in once per tool:** Open a terminal, run each installed CLI (`claude`, `agy`, `codex`, `gemini`), and complete its login/authentication flow. You can verify it works by running its quota command inside the CLI (`/usage` for Claude, `/quota` for Antigravity, `/status` for Codex, `/stats model` for Gemini).
3. **Launch `hmtl`:** Once signed in, `hmtl` probes your enabled agents automatically on startup and on the refresh timer.

### Linux

Download the `.tar.gz` or `.AppImage` from GitHub Releases, or build from source:

```bash
cargo install --path .
```

### Windows

Download `hmtl-<version>-x86_64-windows.zip` from GitHub Releases and extract it (for example to `%LOCALAPPDATA%\Programs\hmtl\`), then run `hmtl.exe`. See `packaging/INSTALL-windows.txt` for details.

## Building from source

```bash
git clone <repo-url> hmtl
cd hmtl
cargo build --release
```

The compiled binary is at `target/release/hmtl`.

## Usage

Launch the desktop GUI (default):

```bash
hmtl
```

Start minimized to the system tray:

```bash
hmtl --tray
```

Print an aligned quota table to stdout:

```bash
hmtl --cli
```

Print pretty JSON or single-line Waybar JSON:

```bash
hmtl --json
hmtl --waybar
```

Bypass the cache and probe all enabled providers fresh:

```bash
hmtl --cli --refresh
```

Use an alternate configuration file:

```bash
hmtl --config /path/to/config.toml
```

### Waybar

Add a custom module to your Waybar config:

```json
"custom/hmtl": {
    "exec": "hmtl --waybar",
    "interval": 300,
    "return-type": "json"
}
```

### Configuration

`hmtl` reads `~/.config/hmtl/config.toml` on Linux or `%APPDATA%\hmtl\config.toml` on Windows (created when you click **Save** in the GUI settings panel):

```toml
refresh_seconds = 300
timeout_seconds = 20
enabled_providers = ["claude", "agy", "opencode", "codex", "gemini"]
theme = "system"
compact_mode = false
minimize_to_tray = true
check_updates = true
notify_weekly_reset = true
```

## FAQ

**Does `hmtl` require API keys?**
No. It queries each installed CLI tool's own `/usage` view inside a pseudo-terminal.

**Does probing leave behind empty chat sessions?**
No. `hmtl` snapshots each provider's session directories before probing and removes new entries created during the probe.

**What happens if a desktop environment has no system tray?**
`hmtl` logs a warning to stderr and continues running in normal window mode.

---

### Notes

Built and maintained with the help of AI.
