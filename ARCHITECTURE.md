# AeroSpace for Windows (Rust) Architecture Plan

## Goal

Build a native Windows tiling window manager in Rust that preserves AeroSpace's i3-inspired tree model, virtual workspaces, modal keybindings, CLI/IPC protocol, and full `aerospace.toml` configuration compatibility, with toolchain and tasks managed via `mise`.

## Architectural decision (Shape B over Shape A)

We compared a single-crate binary (Shape A) against a 5-crate Cargo workspace separating pure domain/engine logic from Win32 FFI (Shape B). We chose Shape B so every piece of state has one owner, business logic stays pure and testable without OS side effects, and Win32 boundary code remains thin.

```
d:\workspace\aerospace-windows\aerospace-win\
├── mise.toml                 # Pinned Rust 1.98.1 toolchain + workspace tasks
├── Cargo.toml                # Cargo workspace manifest
├── decisions.tsv             # Append-only decision and verification trail
└── crates\
    ├── aerospace-core\       # Pure domain types, aerospace.toml parser, shell lexer/parser, 45+2 CLI/config commands, keymaps, format interpolation
    ├── aerospace-engine\     # Pure tiling WM state machine: arena tree, normalization, tiles/accordion/floating layout, gaps, workspace-monitor binding, command executor -> PlatformEffects
    ├── aerospace-ipc\        # Wire protocol (u32 LE handshake v1 + u32 LE length-prefixed UTF-8 JSON) over Windows Named Pipes
    ├── aerospace-win32\      # Thin Win32 adapter: EnumDisplayMonitors, EnumWindows + DWM extended frame compensation, SetWindowPos/DeferWindowPos, WH_KEYBOARD_LL modal hotkeys, SetWinEventHook, tray icon, Registry auto-start, config file watcher, audio volume
    └── aerospace-app\        # Binaries: `aerospace-win` (daemon + tray + IPC server) and `aerospace` (CLI client)
```

## Key cross-platform mappings (`aerospace.toml` on Windows)

| AeroSpace concept | Windows implementation |
|---|---|
| Config discovery | `--config-path`, else `%USERPROFILE%\.aerospace.toml`, else `%XDG_CONFIG_HOME%\aerospace\aerospace.toml` (or `%USERPROFILE%\.config\aerospace\aerospace.toml`), else bundled `default-config.toml`. Ambiguity when >1 exists matches upstream error behavior. |
| All 26 top-level TOML keys | Parsed and validated with upstream types, defaults, deprecation rules, and `config-version` 1 vs 2 semantics. macOS-only keys (`automatically-unhide-macos-hidden-apps`, `experimental-native-tabs`) are accepted cleanly as no-ops (with reload warning on `experimental-native-tabs`). |
| Key modifiers & 105 key notations | `alt` -> Alt, `ctrl` -> Ctrl, `shift` -> Shift, `cmd` -> Win key (`VK_LWIN`/`VK_RWIN`). Physical key mapping supports `qwerty`, `dvorak`, `colemak`, and `[key-mapping.key-notation-to-key-code]` via `WH_KEYBOARD_LL` scan-code / VK lookup so modal single-key bindings (`r`, `f`, `esc`) work without `RegisterHotKey` collisions. |
| Virtual workspaces | Hiding inactive workspace windows via `ShowWindow(SW_HIDE)` (restored on focus, disable, exit, or crash handler), applying visible workspaces first then hiding invisible ones to avoid flicker. |
| Window borders | Compensates Windows 10/11 DWM invisible resize borders (`DWMWA_EXTENDED_FRAME_BOUNDS` delta vs `GetWindowRect`) so tiled windows align flush with exact configured `gaps`. |
| `on-window-detected` `app-id` | Matches lowercase executable stem (e.g. `code`, `wt`, `chrome`, `firefox`) or full executable filename / AUMID; `app-name` uses friendly process/product name; `window-title` uses `GetWindowTextW`. |
| `exec-and-forget` | Runs via `cmd.exe /C` (or `sh` if explicitly invoked) with `[exec]` environment inheritance and `${VAR}` interpolation. |
| IPC socket | Windows Named Pipe `\\.\pipe\aerospace-win-<username>` with exact upstream 4-byte LE protocol version handshake (`1`) and 4-byte LE length-prefixed JSON (`ClientRequest`, `ServerAnswer`, `ServerEvent` streaming for `subscribe`). |

## Execution phases and verification gates

1. **Scaffold & mise setup**: `mise.toml`, workspace `Cargo.toml`, 5 crate skeletons. Gate: `mise exec -- cargo check --workspace`.
2. **`aerospace-core`**: Branded types, keymap + presets, shell lexer/parser, all 45+2 command parsers, `%`-interpolation, `${VAR}` interpolation, complete `aerospace.toml` parser & validator. Gate: upstream `default-config.toml` and `i3-like-config-example.toml` parse with 0 errors/0 warnings + full unit test suite green.
3. **`aerospace-engine`**: Arena tree, normalization (`flatten`, `opposite-orientation`), `tiles` & `accordion` & `floating` layout math, per-monitor `gaps`, virtual workspace/monitor lifecycle, full command execution, `on-window-detected` evaluation. Gate: comprehensive pure state-machine test suite green.
4. **`aerospace-ipc`**: Protocol framing, handshake, Named Pipe server/client + `subscribe` streaming. Gate: live local Named Pipe round-trip & streaming integration tests green.
5. **`aerospace-win32`**: Win32 monitor/window enumeration, DWM frame compensation, window positioning/hiding/focus/close/restore-on-drop, `WH_KEYBOARD_LL` modal hotkey engine, `SetWinEventHook` listener, tray icon, Registry `start-at-login`, file watcher `auto-reload-config`, Core Audio/AppCommand `volume`. Gate: `cargo test` + live enumeration smoke test against the host Windows session.
6. **`aerospace-app` (`aerospace-win` + `aerospace`)**: Event loop combining WinEvents, hotkeys, tray, file watcher, and Named Pipe server; CLI binary with upstream flags, env vars, stdin handling, and exit codes (0/1/2). Gate: `mise run release`, `mise run verify-configs`, and live daemon + CLI end-to-end verification on this Windows machine.
