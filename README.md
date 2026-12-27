# aerospace-win

A native Windows tiling window manager written in Rust, modeled after [AeroSpace](https://github.com/nikitabobko/AeroSpace) and compatible with `aerospace.toml`.

## Features

- Full `aerospace.toml` schema support (all 26 top-level keys, `config-version` 1 and 2, per-monitor `[gaps]`, `[key-mapping]` presets `qwerty` / `dvorak` / `colemak`, `[mode.<name>.binding]`, `[workspace-to-monitor-force-assignment]`, `[exec]` `${VAR}` interpolation, `[[on-window-detected]]`, shell grammar, and 45 subcommands).
- i3-inspired container tree with `tiles` / `accordion` / `floating` layouts, automatic container normalization (`flatten` and `opposite-orientation`), and instant virtual workspace switching (`DWMWA_TRANSITIONS_FORCEDISABLED`).
- Per-Monitor DPI Awareness V2 and `DWMWA_EXTENDED_FRAME_BOUNDS` invisible border compensation so tiled windows align cleanly with configured `gaps`.
- Click-through rounded focused-window border overlay (`[focused-border]`).
- 120Hz+ `DwmFlush()` VSync-locked Kitty-style 4-corner cursor trail animation (`[cursor-trail]`) on `move-mouse` jumps.
- Borderless dynamic taskbar tray icon displaying the current workspace name (adapts to Windows dark/light theme), plus a right-click menu listing all workspaces and windows inside each workspace.
- Windows Named Pipe IPC (`\\.\pipe\aerospace-win-<username>`) with the AeroSpace v1 length-prefixed JSON protocol and `subscribe` event streaming.
- Crash recovery for hidden workspace windows, single-instance lock, GUI-subsystem release build (no console window on startup), and Registry `start-at-login`.

## Toolchain and tasks

Toolchain and workspace tasks are managed with `mise` ([mise.toml](mise.toml)):

```powershell
mise trust
mise run test            # Run all workspace tests
mise run clippy          # Lint all crates with -D warnings
mise run verify-configs  # Validate bundled AeroSpace default and i3-like configs
mise run release         # Build target/release/aerospace-win.exe and target/release/aerospace.exe
```

## Quick start

```powershell
# Optional: copy default config to %USERPROFILE%\.aerospace.toml
Copy-Item crates\aerospace-core\src\default-config.toml "$env:USERPROFILE\.aerospace.toml"

# Validate config
.\target\release\aerospace-win.exe --check-config

# Start window manager daemon (GUI subsystem, runs in system tray)
.\target\release\aerospace-win.exe

# Query or control via CLI
.\target\release\aerospace.exe --version
.\target\release\aerospace.exe list-windows --all
.\target\release\aerospace.exe list-workspaces --all
.\target\release\aerospace.exe reload-config
```

## Config discovery

1. `--config-path <path>`
2. `%USERPROFILE%\.aerospace.toml`
3. `%XDG_CONFIG_HOME%\aerospace\aerospace.toml` (or `%USERPROFILE%\.config\aerospace\aerospace.toml`)
4. Bundled `default-config.toml` if none exists

## Optional Windows extensions in `aerospace.toml`

Both sections are optional and enabled with defaults when omitted, keeping full compatibility with upstream macOS `aerospace.toml` files:

```toml
[focused-border]
enabled = true
color = '#7c8fa6'
width = 3
radius = 8
show-in-fullscreen = false

[cursor-trail]
enabled = true
color = '#8fa6c2'
decay-fast-ms = 60
decay-slow-ms = 240
size = 16
opacity = 205
```

## Versioning

Starting from `v0.21.0`, `aerospace-win` is maintained independently and follows standard Semantic Versioning (`MAJOR.MINOR.PATCH`, tagged as `vX.Y.Z`) rather than tracking upstream AeroSpace's `0.20.0-win.N` suffix.

## Workspace layout

- `crates/aerospace-core`: Domain types, `aerospace.toml` parser, shell lexer/parser, 45+2 command parsers, keymaps, `%`-format interpolator.
- `crates/aerospace-engine`: Pure tiling tree state machine, normalization, `tiles`/`accordion`/`floating` layout math, virtual workspaces, command executor.
- `crates/aerospace-ipc`: Windows Named Pipe transport with v1 handshake and length-prefixed JSON framing.
- `crates/aerospace-win32`: Win32 display/window APIs, DWM frame compensation, `WH_KEYBOARD_LL` modal hotkeys, `SetWinEventHook`, focused border overlay, Kitty cursor trail overlay, dynamic tray icon and menu, Registry `start-at-login`, Core Audio `volume`, config watcher.
- `crates/aerospace-app`: `aerospace-win` daemon and `aerospace` CLI binaries.
