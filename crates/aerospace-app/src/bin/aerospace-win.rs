#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use aerospace_core::command::{
    parse_cmd_args, CmdArgs, LayoutArg, ParseCmdError, ParseOptions, SubscribeEvent,
};
use aerospace_core::config::{
    discover_config_path, parse_config, Config, DiscoveredConfig, DEFAULT_CONFIG_TOML,
};
use aerospace_core::model::{compare_logical, Layout, WindowId};
use aerospace_engine::commands::{
    execute_command, execute_shell, trigger_hotkey, CommandOutput, ExecContext, EXIT_FAIL, EXIT_OK,
};
use aerospace_engine::layout::apply_layout;
use aerospace_engine::persistence::{deserialize_layout, restore_layout, LayoutAutoSaver};
use aerospace_engine::tree::{PlatformEffect, WindowPlacement, WindowSnapshot, WmEvent, WmState};
use aerospace_ipc::{
    default_pipe_name, ClientRequest, PipeListener, PipeStream, ServerAnswer,
};
use aerospace_win32::border::{restore_window_border_color, BorderController};
use aerospace_win32::cursor_trail::CursorTrailController;
use aerospace_win32::events::{start_win_event_thread, WinEvent};
use aerospace_win32::hotkeys::{start_keyboard_hook_thread, update_hotkey_table, HotkeyEvent};
use aerospace_win32::monitors::enumerate_monitors;
use aerospace_win32::mouse_lock::MouseLockController;
use aerospace_win32::scroll_animator::{ScrollAnimItem, ScrollAnimator};
use aerospace_win32::system::{
    attach_parent_console, enable_per_monitor_dpi_awareness, execute_volume,
    install_ctrl_c_handler, layout_state_path, load_and_clear_crashed_hidden_windows,
    persist_hidden_windows, set_start_at_login, spawn_process_detached, spawn_shell_detached,
    ConfigWatcher, SingleInstanceGuard,
};
use aerospace_win32::tray::{
    start_tray_thread, update_tray_snapshot, TrayAction, TraySnapshot, TrayWindowEntry,
    TrayWorkspaceEntry,
};
use aerospace_win32::workspace_bar::{
    MonitorBarSpec, WorkspaceBarController, WorkspaceBarItem, WorkspaceBarSnapshot,
    WorkspaceChipState,
};
use aerospace_win32::windows_api::{
    batch_park_windows_offscreen, batch_set_window_rects, close_window, dwm_flush,
    ensure_window_onscreen, enumerate_windows, focus_empty_workspace, focus_window,
    get_cursor_pos, get_foreground_window, get_visible_window_rect, get_window_title,
    hwnd_from_id, inspect_window, is_window_visible, park_window_offscreen,
    probe_window_live_state, restore_window_transitions, set_cursor_pos, set_window_rect,
    show_window, taskbar_delete_tab, OsWindowInfo,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

static PANIC_HIDDEN_WINDOWS: OnceLock<Mutex<Vec<WindowId>>> = OnceLock::new();

struct CliOpts {
    config_path: Option<PathBuf>,
    pipe_name: String,
    check_config: bool,
    no_tray: bool,
    no_manage_windows: bool,
}

enum DaemonMsg {
    Hotkey(HotkeyEvent),
    WinEvent(WinEvent),
    Tray(TrayAction),
    ConfigFileChanged,
    IpcRequest {
        req: ClientRequest,
        reply_tx: Sender<ServerAnswer>,
    },
    IpcSubscribe {
        events: HashSet<String>,
        send_initial: bool,
        stream: PipeStream,
    },
    Shutdown,
}

struct Subscriber {
    events: HashSet<String>,
    tx: SyncSender<WmEvent>,
}

fn parse_cli_opts() -> Result<CliOpts, String> {
    let mut opts = CliOpts {
        config_path: None,
        pipe_name: std::env::var("AEROSPACE_PIPE_NAME").unwrap_or_else(|_| default_pipe_name()),
        check_config: false,
        no_tray: false,
        no_manage_windows: false,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!(
                    "USAGE: aerospace-win [--config-path <path>] [--pipe <name>] [--check-config] [--no-tray] [--no-manage-windows]"
                );
                std::process::exit(0);
            }
            "-v" | "--version" => {
                println!("aerospace-win {SERVER_VERSION}");
                std::process::exit(0);
            }
            "--config-path" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "'--config-path' requires a file path".to_string())?;
                opts.config_path = Some(PathBuf::from(val));
                i += 2;
            }
            "--pipe" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "'--pipe' requires a pipe name".to_string())?;
                opts.pipe_name = val.clone();
                i += 2;
            }
            "--check-config" => {
                opts.check_config = true;
                i += 1;
            }
            "--no-tray" => {
                opts.no_tray = true;
                i += 1;
            }
            "--no-manage-windows" => {
                opts.no_manage_windows = true;
                i += 1;
            }
            other => return Err(format!("Unknown option '{other}'")),
        }
    }
    Ok(opts)
}

struct LoadedConfig {
    config: Config,
    path: Option<PathBuf>,
    errors: Vec<String>,
    warnings: Vec<String>,
    prevent_reload: bool,
}

fn load_config(explicit: Option<&Path>) -> Result<LoadedConfig, String> {
    match discover_config_path(explicit) {
        DiscoveredConfig::Explicit(p) => {
            if !p.exists() {
                return Err(format!("Config file does not exist: {}", p.display()));
            }
            let content = std::fs::read_to_string(&p)
                .map_err(|e| format!("Failed to read {}: {e}", p.display()))?;
            let res = parse_config(&content);
            Ok(LoadedConfig {
                config: res.config,
                path: Some(p),
                errors: res.errors,
                warnings: res.warnings,
                prevent_reload: res.prevent_config_reload,
            })
        }
        DiscoveredConfig::UserFile(p) => {
            let content = std::fs::read_to_string(&p)
                .map_err(|e| format!("Failed to read {}: {e}", p.display()))?;
            let res = parse_config(&content);
            Ok(LoadedConfig {
                config: res.config,
                path: Some(p),
                errors: res.errors,
                warnings: res.warnings,
                prevent_reload: res.prevent_config_reload,
            })
        }
        DiscoveredConfig::BundledDefault => {
            let res = parse_config(DEFAULT_CONFIG_TOML);
            Ok(LoadedConfig {
                config: res.config,
                path: None,
                errors: res.errors,
                warnings: res.warnings,
                prevent_reload: res.prevent_config_reload,
            })
        }
        DiscoveredConfig::Ambiguous(paths) => {
            let joined = paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let fallback = parse_config(DEFAULT_CONFIG_TOML);
            Ok(LoadedConfig {
                config: fallback.config,
                path: None,
                errors: vec![format!("Ambiguous config files found: {joined}")],
                warnings: Vec::new(),
                prevent_reload: true,
            })
        }
    }
}

fn os_to_snapshot(info: OsWindowInfo) -> WindowSnapshot {
    WindowSnapshot {
        id: info.id,
        title: info.title,
        app_bundle_id: info.app_bundle_id,
        app_name: info.app_name,
        app_pid: info.app_pid,
        app_exec_path: info.app_exec_path,
        rect: info.rect,
        is_minimized: info.is_minimized,
        is_floating_heuristic: info.is_floating_heuristic,
    }
}

fn main() -> ExitCode {
    if std::env::args().any(|a| matches!(a.as_str(), "-h" | "--help" | "-v" | "--version" | "--check-config")) {
        attach_parent_console();
    }
    enable_per_monitor_dpi_awareness();
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    if let Ok(log_path) = std::env::var("AEROSPACE_LOG_FILE") {
        if let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_ansi(false)
                .with_writer(Mutex::new(file))
                .init();
        } else {
            tracing_subscriber::fmt().with_env_filter(env_filter).init();
        }
    } else {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    }

    let opts = match parse_cli_opts() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };

    let loaded = match load_config(opts.config_path.as_deref()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };

    if opts.check_config {
        for w in &loaded.warnings {
            eprintln!("WARNING: {w}");
        }
        for e in &loaded.errors {
            eprintln!("ERROR: {e}");
        }
        if !loaded.errors.is_empty() {
            return ExitCode::from(2);
        }
        println!(
            "Config OK: {} (version={}, modes={}, persistent_workspaces={})",
            loaded
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<bundled default-config.toml>".to_string()),
            loaded.config.config_version,
            loaded.config.modes.len(),
            loaded.config.persistent_workspaces.len(),
        );
        return ExitCode::SUCCESS;
    }

    let _single_instance = match SingleInstanceGuard::acquire(&opts.pipe_name) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };

    if !opts.no_manage_windows {
        // Recover any windows left hidden or parked off-screen by an unclean previous exit.
        for raw_id in load_and_clear_crashed_hidden_windows() {
            let wid = WindowId(raw_id);
            show_window(wid);
            ensure_window_onscreen(wid);
        }
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(lock) = PANIC_HIDDEN_WINDOWS.get() {
                if let Ok(ids) = lock.lock() {
                    for &wid in ids.iter() {
                        show_window(wid);
                        ensure_window_onscreen(wid);
                    }
                }
            }
            persist_hidden_windows(&[]);
            default_hook(info);
        }));
    }

    for w in &loaded.warnings {
        tracing::warn!("Config warning: {w}");
    }
    for e in &loaded.errors {
        tracing::error!("Config error: {e}");
    }

    let monitors = enumerate_monitors();
    let config_path_str = loaded.path.as_ref().map(|p| p.display().to_string());
    let mut state = WmState::new(loaded.config, config_path_str, monitors);
    state.mouse_position = get_cursor_pos();

    let layout_save_path = if !opts.no_manage_windows {
        layout_state_path()
    } else {
        None
    };
    let initial_saved_layout_json = layout_save_path
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok());

    // Initial window discovery.
    let tracked_hidden: HashSet<WindowId> = HashSet::new();
    let initial_windows = enumerate_windows(&tracked_hidden);
    for w in initial_windows {
        state.add_window(os_to_snapshot(w), true);
    }
    if let Some(ref json) = initial_saved_layout_json {
        match deserialize_layout(json) {
            Ok(saved) => {
                let restored = restore_layout(&mut state, &saved);
                tracing::info!("restored {restored} windows from saved layout state");
            }
            Err(e) => {
                tracing::warn!("ignoring invalid saved layout state: {e}");
            }
        }
    }
    if let Some(fg) = get_foreground_window() {
        if let Some(w) = state.windows.get(&fg) {
            let ws = w.workspace.clone();
            state.set_focus(ws, Some(fg));
        }
    }

    if !opts.no_manage_windows {
        if state.config.start_at_login {
            let _ = set_start_at_login(true);
        }
        apply_layout(&mut state);
        let startup = state.config.after_startup_command.clone();
        if !startup.is_empty() {
            let _ = execute_shell(&mut state, &startup, &ExecContext::default());
            apply_layout(&mut state);
        }
    }

    let (tx, rx): (Sender<DaemonMsg>, Receiver<DaemonMsg>) = mpsc::channel();
    let (sig_tx, sig_rx) = mpsc::channel();
    install_ctrl_c_handler(sig_tx);
    let tx_sig = tx.clone();
    thread::spawn(move || {
        if sig_rx.recv().is_ok() {
            let _ = tx_sig.send(DaemonMsg::Shutdown);
        }
    });

    let mut subscribers: Vec<Subscriber> = Vec::new();
    let mut hidden_by_wm: HashSet<WindowId> = HashSet::new();
    let mut parked_niri: HashSet<WindowId> = HashSet::new();
    let mut border = if !opts.no_manage_windows {
        Some(BorderController::start())
    } else {
        None
    };
    let cursor_trail = if !opts.no_manage_windows {
        Some(CursorTrailController::start())
    } else {
        None
    };
    let scroll_animator = if !opts.no_manage_windows {
        Some(ScrollAnimator::start(border.as_ref().map(|b| b.sync_handle())))
    } else {
        None
    };
    let mut mouse_lock = if !opts.no_manage_windows {
        Some(MouseLockController::new())
    } else {
        None
    };
    let mut workspace_bar = if !opts.no_manage_windows {
        let (bar_tx, bar_rx) = mpsc::channel();
        let tx_bar = tx.clone();
        thread::spawn(move || {
            while let Ok(act) = bar_rx.recv() {
                if tx_bar.send(DaemonMsg::Tray(act)).is_err() {
                    break;
                }
            }
        });
        let ctrl = WorkspaceBarController::start(bar_tx);
        ctrl.sync(build_workspace_bar_snapshot(&state));
        Some(ctrl)
    } else {
        None
    };
    flush_effects(
        &mut state,
        &mut subscribers,
        &mut hidden_by_wm,
        &mut parked_niri,
        &mut border,
        &cursor_trail,
        &scroll_animator,
        &mut mouse_lock,
        &workspace_bar,
        opts.no_manage_windows,
    );

    if !opts.no_manage_windows {
        update_hotkey_table(&state.config, &state.active_mode, state.enabled);
        let (hk_tx, hk_rx) = mpsc::channel();
        start_keyboard_hook_thread(hk_tx);
        let tx_hk = tx.clone();
        thread::spawn(move || {
            while let Ok(ev) = hk_rx.recv() {
                if tx_hk.send(DaemonMsg::Hotkey(ev)).is_err() {
                    break;
                }
            }
        });

        let (we_tx, we_rx) = mpsc::channel();
        start_win_event_thread(we_tx);
        let tx_we = tx.clone();
        thread::spawn(move || {
            while let Ok(ev) = we_rx.recv() {
                if tx_we.send(DaemonMsg::WinEvent(ev)).is_err() {
                    break;
                }
            }
        });
    }

    if !opts.no_tray {
        update_tray_snapshot(build_tray_snapshot(&state));
        let (tray_tx, tray_rx) = mpsc::channel();
        start_tray_thread(tray_tx);
        let tx_tray = tx.clone();
        thread::spawn(move || {
            while let Ok(act) = tray_rx.recv() {
                if tx_tray.send(DaemonMsg::Tray(act)).is_err() {
                    break;
                }
            }
        });
    }

    let mut _watcher = setup_watcher(&state, loaded.path.as_deref(), &tx);

    let layout_save_idle = std::env::var("AEROSPACE_LAYOUT_SAVE_IDLE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(5));
    let mut layout_saver = layout_save_path.as_ref().map(|_| {
        let mut saver = LayoutAutoSaver::new(layout_save_idle, initial_saved_layout_json);
        saver.observe(&state, Instant::now());
        saver
    });

    // Start Named Pipe IPC server thread.
    let stop_ipc = Arc::new(AtomicBool::new(false));
    start_ipc_server(opts.pipe_name.clone(), tx.clone(), Arc::clone(&stop_ipc));
    tracing::info!(
        "aerospace-win {SERVER_VERSION} running (pipe={}, monitors={}, windows={})",
        opts.pipe_name,
        state.monitors.len(),
        state.windows.len()
    );

    // Main event loop.
    loop {
        let msg = match layout_saver
            .as_ref()
            .and_then(|s| s.time_until_flush(Instant::now()))
        {
            Some(wait) => match rx.recv_timeout(wait) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    if let (Some(saver), Some(path)) =
                        (layout_saver.as_mut(), layout_save_path.as_deref())
                    {
                        match saver.flush_if_ready(Instant::now(), path) {
                            Ok(true) => {
                                tracing::debug!("auto-saved layout state to {}", path.display());
                            }
                            Ok(false) => {}
                            Err(e) => {
                                tracing::warn!(
                                    "failed to auto-save layout state to {}: {e}",
                                    path.display()
                                );
                            }
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            },
        };

        let mut state_may_have_changed = false;
        match msg {
            DaemonMsg::Shutdown => break,
            DaemonMsg::Hotkey(ev) => {
                tracing::debug!("hotkey mode={} binding={}", ev.mode, ev.binding_code);
                if !opts.no_manage_windows {
                    reconcile_os_windows(&mut state, &mut hidden_by_wm, &mut parked_niri);
                }
                state.mouse_position = get_cursor_pos();
                let _ = trigger_hotkey(&mut state, &ev.mode, &ev.binding_code);
                update_hotkey_table(&state.config, &state.active_mode, state.enabled);
                flush_effects(
                    &mut state,
                    &mut subscribers,
                    &mut hidden_by_wm,
                    &mut parked_niri,
                    &mut border,
                    &cursor_trail,
                    &scroll_animator,
                    &mut mouse_lock,
                    &workspace_bar,
                    opts.no_manage_windows,
                );
                state_may_have_changed = true;
            }
            DaemonMsg::WinEvent(ev) => {
                handle_win_event(&mut state, ev, &hidden_by_wm, &mut parked_niri);
                flush_effects(
                    &mut state,
                    &mut subscribers,
                    &mut hidden_by_wm,
                    &mut parked_niri,
                    &mut border,
                    &cursor_trail,
                    &scroll_animator,
                    &mut mouse_lock,
                    &workspace_bar,
                    opts.no_manage_windows,
                );
                state_may_have_changed = true;
            }
            DaemonMsg::Tray(act) => match act {
                TrayAction::Quit => break,
                TrayAction::ToggleEnable => {
                    let _ = execute_command(
                        &mut state,
                        &CmdArgs::Enable {
                            state: aerospace_core::command::EnableState::Toggle,
                            fail_if_noop: false,
                        },
                        &ExecContext::default(),
                    );
                    update_hotkey_table(&state.config, &state.active_mode, state.enabled);
                    flush_effects(
                        &mut state,
                        &mut subscribers,
                        &mut hidden_by_wm,
                        &mut parked_niri,
                        &mut border,
                        &cursor_trail,
                        &scroll_animator,
                        &mut mouse_lock,
                        &workspace_bar,
                        opts.no_manage_windows,
                    );
                    state_may_have_changed = true;
                }
                TrayAction::ReloadConfig => {
                    let _ = reload_config_live(
                        &mut state,
                        opts.config_path.as_deref(),
                        false,
                        false,
                        &mut _watcher,
                        &tx,
                        opts.no_manage_windows,
                    );
                    flush_effects(
                        &mut state,
                        &mut subscribers,
                        &mut hidden_by_wm,
                        &mut parked_niri,
                        &mut border,
                        &cursor_trail,
                        &scroll_animator,
                        &mut mouse_lock,
                        &workspace_bar,
                        opts.no_manage_windows,
                    );
                    state_may_have_changed = true;
                }
                TrayAction::DisplayChanged => {
                    state.update_monitors(enumerate_monitors());
                    apply_layout(&mut state);
                    flush_effects(
                        &mut state,
                        &mut subscribers,
                        &mut hidden_by_wm,
                        &mut parked_niri,
                        &mut border,
                        &cursor_trail,
                        &scroll_animator,
                        &mut mouse_lock,
                        &workspace_bar,
                        opts.no_manage_windows,
                    );
                    if !opts.no_manage_windows {
                        let repark: Vec<(WindowId, Option<aerospace_core::model::Rect>)> =
                            parked_niri
                                .iter()
                                .chain(hidden_by_wm.iter())
                                .copied()
                                .map(|wid| (wid, is_window_in_visible_niri_workspace(&state, wid)))
                                .collect();
                        if !repark.is_empty() {
                            batch_park_windows_offscreen(&repark);
                        }
                        for &wid in &hidden_by_wm {
                            taskbar_delete_tab(wid);
                        }
                    }
                    if let Some(ref wb) = workspace_bar {
                        wb.force_sync(build_workspace_bar_snapshot(&state));
                    }
                    state_may_have_changed = true;
                }
                TrayAction::SwitchWorkspace(ws_name) => {
                    if !opts.no_manage_windows {
                        reconcile_os_windows(&mut state, &mut hidden_by_wm, &mut parked_niri);
                    }
                    state.mouse_position = get_cursor_pos();
                    state.set_focus(ws_name, None);
                    state.refresh_model();
                    apply_layout(&mut state);
                    flush_effects(
                        &mut state,
                        &mut subscribers,
                        &mut hidden_by_wm,
                        &mut parked_niri,
                        &mut border,
                        &cursor_trail,
                        &scroll_animator,
                        &mut mouse_lock,
                        &workspace_bar,
                        opts.no_manage_windows,
                    );
                    state_may_have_changed = true;
                }
                TrayAction::FocusWindow(wid) => {
                    if let Some(w) = state.windows.get(&wid) {
                        state.mouse_position = get_cursor_pos();
                        let ws_name = w.workspace.clone();
                        state.set_focus(ws_name, Some(wid));
                        state.refresh_model();
                        apply_layout(&mut state);
                        flush_effects(
                            &mut state,
                            &mut subscribers,
                            &mut hidden_by_wm,
                            &mut parked_niri,
                            &mut border,
                            &cursor_trail,
                            &scroll_animator,
                            &mut mouse_lock,
                            &workspace_bar,
                            opts.no_manage_windows,
                        );
                        state_may_have_changed = true;
                    }
                }
            },
            DaemonMsg::ConfigFileChanged => {
                let _ = reload_config_live(
                    &mut state,
                    opts.config_path.as_deref(),
                    false,
                    false,
                    &mut _watcher,
                    &tx,
                    opts.no_manage_windows,
                );
                flush_effects(
                    &mut state,
                    &mut subscribers,
                    &mut hidden_by_wm,
                    &mut parked_niri,
                    &mut border,
                    &cursor_trail,
                    &scroll_animator,
                    &mut mouse_lock,
                    &workspace_bar,
                    opts.no_manage_windows,
                );
                state_may_have_changed = true;
            }
            DaemonMsg::IpcRequest { req, reply_tx } => {
                if !opts.no_manage_windows {
                    reconcile_os_windows(&mut state, &mut hidden_by_wm, &mut parked_niri);
                }
                state.mouse_position = get_cursor_pos();
                let answer = handle_ipc_request(
                    &mut state,
                    req,
                    opts.config_path.as_deref(),
                    &mut _watcher,
                    &tx,
                    opts.no_manage_windows,
                );
                flush_effects(
                    &mut state,
                    &mut subscribers,
                    &mut hidden_by_wm,
                    &mut parked_niri,
                    &mut border,
                    &cursor_trail,
                    &scroll_animator,
                    &mut mouse_lock,
                    &workspace_bar,
                    opts.no_manage_windows,
                );
                let _ = reply_tx.send(answer);
                state_may_have_changed = true;
            }
            DaemonMsg::IpcSubscribe {
                events,
                send_initial,
                mut stream,
            } => {
                let initial = if send_initial {
                    build_initial_events(&state, &events)
                } else {
                    Vec::new()
                };
                let (sub_tx, sub_rx) = mpsc::sync_channel::<WmEvent>(64);
                thread::spawn(move || {
                    for init_ev in initial {
                        if stream.write_frame(&init_ev).is_err() {
                            return;
                        }
                    }
                    while let Ok(ev) = sub_rx.recv() {
                        if stream.write_frame(&ev).is_err() {
                            break;
                        }
                    }
                });
                subscribers.push(Subscriber { events, tx: sub_tx });
            }
        }

        if state_may_have_changed {
            if let Some(ref mut saver) = layout_saver {
                saver.observe(&state, Instant::now());
            }
        }
    }

    // Clean shutdown: restore EVERY hidden window and native DWM border so nothing is ever lost.
    stop_ipc.store(true, Ordering::Relaxed);
    if let Some(ref mut b) = border {
        b.shutdown();
    }
    if let Some(ref ct) = cursor_trail {
        ct.shutdown();
    }
    if let Some(ref sa) = scroll_animator {
        sa.shutdown();
    }
    if let Some(ref mut ml) = mouse_lock {
        ml.shutdown();
    }
    if let Some(ref mut wb) = workspace_bar {
        wb.shutdown();
    }
    if !opts.no_manage_windows {
        for wid in hidden_by_wm {
            show_window(wid);
            ensure_window_onscreen(wid);
        }
        for wid in parked_niri {
            ensure_window_onscreen(wid);
        }
        for &wid in state.windows.keys() {
            restore_window_transitions(wid);
            restore_window_border_color(wid);
        }
        persist_hidden_windows(&[]);
    }
    tracing::info!("aerospace-win shut down cleanly");
    ExitCode::SUCCESS
}

fn setup_watcher(
    state: &WmState,
    config_path: Option<&Path>,
    tx: &Sender<DaemonMsg>,
) -> Option<ConfigWatcher> {
    if !state.config.auto_reload_config {
        return None;
    }
    let path = config_path
        .map(PathBuf::from)
        .or_else(|| state.config_path.as_ref().map(PathBuf::from))?;
    let (w_tx, w_rx) = mpsc::channel();
    match ConfigWatcher::watch(&path, w_tx) {
        Ok(w) => {
            let tx_c = tx.clone();
            thread::spawn(move || {
                while w_rx.recv().is_ok() {
                    if tx_c.send(DaemonMsg::ConfigFileChanged).is_err() {
                        break;
                    }
                }
            });
            Some(w)
        }
        Err(e) => {
            tracing::warn!("{e}");
            None
        }
    }
}

/// Cheap (<0.1ms) reconciliation against live Win32 state to heal dropped WinEvent hooks:
/// prunes dead HWNDs, re-syncs drifted iconic state, and heals externally unhidden/hidden windows.
fn reconcile_os_windows(
    state: &mut WmState,
    hidden_by_wm: &mut HashSet<WindowId>,
    parked_niri: &mut HashSet<WindowId>,
) {
    let ids: Vec<WindowId> = state.windows.keys().copied().collect();
    let mut dirty = false;
    for wid in ids {
        let live = probe_window_live_state(wid);
        if !live.exists {
            hidden_by_wm.remove(&wid);
            parked_niri.remove(&wid);
            if state.remove_window(wid) {
                dirty = true;
            }
            continue;
        }
        let Some((is_minimized_model, is_hidden_model)) = state
            .windows
            .get(&wid)
            .map(|w| (matches!(w.placement, WindowPlacement::Minimized(_)), w.is_hidden))
        else {
            continue;
        };
        if live.is_iconic != is_minimized_model {
            state.update_window_metadata(wid, None, None, Some(live.is_iconic));
            dirty = true;
            continue;
        }
        if !is_hidden_model && !live.is_visible && !live.is_iconic && !hidden_by_wm.contains(&wid) {
            // App hid itself to tray without delivering WinEvent::Hidden.
            parked_niri.remove(&wid);
            if state.remove_window(wid) {
                dirty = true;
            }
        }
    }
    if dirty {
        state.refresh_model();
    }
}

fn handle_win_event(
    state: &mut WmState,
    ev: WinEvent,
    hidden_by_wm: &HashSet<WindowId>,
    parked_niri: &mut HashSet<WindowId>,
) {
    match ev {
        WinEvent::Created(wid) | WinEvent::Shown(wid) => {
            if !state.windows.contains_key(&wid) {
                if let Some(info) = inspect_window(hwnd_from_id(wid), hidden_by_wm) {
                    state.add_window(os_to_snapshot(info), false);
                    apply_layout(state);
                }
            }
        }
        WinEvent::Destroyed(wid) => {
            parked_niri.remove(&wid);
            if state.remove_window(wid) {
                apply_layout(state);
            }
        }
        WinEvent::Hidden(wid) => {
            if !hidden_by_wm.contains(&wid) {
                parked_niri.remove(&wid);
                if state.remove_window(wid) {
                    apply_layout(state);
                }
            }
        }
        WinEvent::ForegroundChanged(wid) => {
            if get_foreground_window() != Some(wid) {
                return;
            }
            if let Some(w) = state.windows.get(&wid) {
                if state.focus.window_id != Some(wid) {
                    let ws = w.workspace.clone();
                    let was_hidden = w.is_hidden;
                    let ws_changed = !state.is_workspace_visible(&ws);
                    tracing::debug!("os foreground changed -> {}", wid.0);
                    state.sync_os_focus(ws, wid);
                    if ws_changed
                        || was_hidden
                        || state.window_is_in_focus_sensitive_layout(wid)
                        || !state.pending_focus_callbacks.is_empty()
                    {
                        apply_layout(state);
                    }
                }
            } else if let Some(info) = inspect_window(hwnd_from_id(wid), hidden_by_wm) {
                state.add_window(os_to_snapshot(info), false);
                if let Some(w) = state.windows.get(&wid) {
                    let ws = w.workspace.clone();
                    state.sync_os_focus(ws, wid);
                }
                apply_layout(state);
            }
        }
        WinEvent::MinimizeStart(wid) => {
            state.update_window_metadata(wid, None, None, Some(true));
            apply_layout(state);
        }
        WinEvent::MinimizeEnd(wid) => {
            state.update_window_metadata(wid, None, None, Some(false));
            apply_layout(state);
        }
        WinEvent::MoveSizeEnd(wid) => {
            if state.windows.contains_key(&wid) {
                let rect = get_visible_window_rect(hwnd_from_id(wid));
                state.update_window_metadata(wid, None, Some(rect), None);
                apply_layout(state);
            }
        }
        WinEvent::TitleChanged(wid) => {
            if state.windows.contains_key(&wid) {
                let title = get_window_title(hwnd_from_id(wid));
                state.update_window_metadata(wid, Some(title), None, None);
            }
        }
    }
}

fn handle_ipc_request(
    state: &mut WmState,
    req: ClientRequest,
    explicit_config: Option<&Path>,
    watcher: &mut Option<ConfigWatcher>,
    tx: &Sender<DaemonMsg>,
    no_manage_windows: bool,
) -> ServerAnswer {
    if req.args.is_empty() {
        return ServerAnswer {
            exit_code: EXIT_OK,
            stdout: String::new(),
            stderr: String::new(),
            server_version_and_hash: SERVER_VERSION.to_string(),
        };
    }

    let cmd = match parse_cmd_args(&req.args, ParseOptions::default()) {
        Ok(c) => c,
        Err(ParseCmdError::Help(h)) => {
            return ServerAnswer {
                exit_code: EXIT_OK,
                stdout: h,
                stderr: String::new(),
                server_version_and_hash: SERVER_VERSION.to_string(),
            };
        }
        Err(ParseCmdError::Err(msg)) => {
            return ServerAnswer {
                exit_code: EXIT_FAIL,
                stdout: String::new(),
                stderr: msg,
                server_version_and_hash: SERVER_VERSION.to_string(),
            };
        }
    };

    let out = match cmd {
        CmdArgs::ReloadConfig {
            no_gui: _,
            dry_run,
            warnings_as_errors,
        } => reload_config_live(
            state,
            explicit_config,
            dry_run,
            warnings_as_errors,
            watcher,
            tx,
            no_manage_windows,
        ),
        other => {
            let ctx = ExecContext {
                stdin: req.stdin,
                window_id: req.window_id.map(WindowId),
                workspace: req.workspace,
            };
            let res = execute_command(state, &other, &ctx);
            state.refresh_model();
            apply_layout(state);
            if !no_manage_windows {
                update_hotkey_table(&state.config, &state.active_mode, state.enabled);
            }
            res
        }
    };

    ServerAnswer {
        exit_code: out.exit_code,
        stdout: out.stdout.join("\n"),
        stderr: out.stderr.join("\n"),
        server_version_and_hash: SERVER_VERSION.to_string(),
    }
}

fn reload_config_live(
    state: &mut WmState,
    explicit_config: Option<&Path>,
    dry_run: bool,
    warnings_as_errors: bool,
    watcher: &mut Option<ConfigWatcher>,
    tx: &Sender<DaemonMsg>,
    no_manage_windows: bool,
) -> CommandOutput {
    let loaded = match load_config(explicit_config) {
        Ok(l) => l,
        Err(e) => return CommandOutput::fail(e),
    };

    let mut warnings = loaded.warnings;
    if loaded.config.experimental_native_tabs != state.config.experimental_native_tabs {
        warnings.push(
            "experimental-native-tabs change requires restarting AeroSpace (no-op on Windows)"
                .to_string(),
        );
    }

    let has_errors =
        !loaded.errors.is_empty() || (warnings_as_errors && !warnings.is_empty());

    if !dry_run && !loaded.prevent_reload {
        state.config = loaded.config;
        state.config_path = loaded.path.as_ref().map(|p| p.display().to_string());
        if !state.config.modes.contains_key(&state.active_mode) {
            state.active_mode = "main".to_string();
        }
        state.refresh_model();
        apply_layout(state);
        if !no_manage_windows {
            update_hotkey_table(&state.config, &state.active_mode, state.enabled);
            let _ = set_start_at_login(state.config.start_at_login);
        }
        *watcher = setup_watcher(state, loaded.path.as_deref(), tx);
    }

    CommandOutput {
        exit_code: if has_errors { EXIT_FAIL } else { EXIT_OK },
        stdout: loaded.errors,
        stderr: warnings,
    }
}

fn is_window_in_visible_niri_workspace(
    state: &WmState,
    wid: WindowId,
) -> Option<aerospace_core::model::Rect> {
    let w = state.windows.get(&wid)?;
    if !matches!(w.placement, WindowPlacement::Tiled(_)) || !state.is_workspace_visible(&w.workspace)
    {
        return None;
    }
    let ws = state.workspaces.get(&w.workspace)?;
    let root = state.containers.get(&ws.root_container)?;
    if root.layout != Layout::Niri {
        return None;
    }
    let rect = w
        .last_applied_virtual_rect
        .or_else(|| state.monitor_slot(ws.monitor_id).map(|m| m.info.visible_rect))
        .unwrap_or_default();
    Some(rect)
}

#[allow(clippy::too_many_arguments)]
fn flush_effects(
    state: &mut WmState,
    subscribers: &mut Vec<Subscriber>,
    hidden_by_wm: &mut HashSet<WindowId>,
    parked_niri: &mut HashSet<WindowId>,
    border: &mut Option<BorderController>,
    cursor_trail: &Option<CursorTrailController>,
    scroll_animator: &Option<ScrollAnimator>,
    mouse_lock: &mut Option<MouseLockController>,
    workspace_bar: &Option<WorkspaceBarController>,
    no_manage_windows: bool,
) {
    if let Some(ref mut ml) = mouse_lock {
        let focused_mon_rect = state
            .monitor_slot(state.focus.monitor_id)
            .map(|m| m.info.rect);
        ml.sync(
            state.enabled && state.config.lock_mouse_to_monitor,
            focused_mon_rect,
        );
    }
    if !no_manage_windows {
        if let Some(ref wb) = workspace_bar {
            wb.sync(build_workspace_bar_snapshot(state));
        }
    }
    let effects = state.drain_effects();
    let mut tracked_changed = false;
    let mut failed_to_tile: Vec<WindowId> = Vec::new();
    let mut deferred_focus: Option<WindowId> = None;
    let mut deferred_focus_empty = false;
    let mut pending_rects: Vec<(WindowId, aerospace_core::model::Rect)> = Vec::new();
    let mut pending_parks: Vec<(WindowId, Option<aerospace_core::model::Rect>)> = Vec::new();
    let mut pending_hides: Vec<WindowId> = Vec::new();
    let mut unparked_shows: Vec<WindowId> = Vec::new();
    let mut pending_scrolls: Vec<(
        aerospace_core::model::Rect,
        Vec<ScrollAnimItem>,
        Vec<WindowId>,
        u32,
    )> = Vec::new();

    for eff in effects {
        match eff {
            PlatformEffect::SetWindowRect { window_id, rect } => {
                if parked_niri.remove(&window_id) {
                    tracked_changed = true;
                }
                if let Some(ref sa) = scroll_animator {
                    sa.cancel_window(window_id);
                }
                pending_rects.push((window_id, rect));
            }
            PlatformEffect::AnimateScroll {
                viewport,
                moves,
                hide_after,
                duration_ms,
            } => {
                let mut anim_items = Vec::with_capacity(moves.len());
                for m in moves {
                    let was_parked = parked_niri.remove(&m.window_id);
                    let was_hidden = hidden_by_wm.remove(&m.window_id);
                    if was_parked || was_hidden {
                        tracked_changed = true;
                    }
                    anim_items.push(ScrollAnimItem {
                        window_id: m.window_id,
                        from: m.from,
                        to: m.to,
                        show_first: m.show_first && !was_parked && !is_window_visible(m.window_id),
                        already_parked: was_parked,
                    });
                }
                for &wid in &hide_after {
                    if parked_niri.insert(wid) {
                        tracked_changed = true;
                    }
                }
                pending_scrolls.push((viewport, anim_items, hide_after, duration_ms));
            }
            PlatformEffect::ShowWindow { window_id } => {
                let was_parked = parked_niri.remove(&window_id);
                let was_hidden = hidden_by_wm.remove(&window_id);
                if let Some(ref sa) = scroll_animator {
                    sa.cancel_window(window_id);
                }
                if was_hidden || was_parked {
                    tracked_changed = true;
                }
                if !no_manage_windows {
                    show_window(window_id);
                    if was_parked || was_hidden {
                        unparked_shows.push(window_id);
                    }
                }
            }
            PlatformEffect::HideWindow { window_id } => {
                if let Some(ref sa) = scroll_animator {
                    sa.cancel_window(window_id);
                }
                let park_rect = is_window_in_visible_niri_workspace(state, window_id);
                if park_rect.is_some() {
                    if hidden_by_wm.remove(&window_id) {
                        tracked_changed = true;
                    }
                    if parked_niri.insert(window_id) {
                        tracked_changed = true;
                    }
                    pending_parks.push((window_id, park_rect));
                } else {
                    if parked_niri.remove(&window_id) {
                        tracked_changed = true;
                    }
                    if hidden_by_wm.insert(window_id) {
                        tracked_changed = true;
                    }
                    pending_hides.push(window_id);
                }
            }
            PlatformEffect::FocusWindow { window_id } => {
                deferred_focus = Some(window_id);
                deferred_focus_empty = false;
            }
            PlatformEffect::FocusEmptyWorkspace => {
                deferred_focus = None;
                deferred_focus_empty = true;
            }
            PlatformEffect::CloseWindow { window_id, .. } => {
                if !no_manage_windows {
                    close_window(window_id);
                }
            }
            PlatformEffect::MoveMouse { from, to } => {
                if !no_manage_windows {
                    set_cursor_pos(to);
                    if let Some(ref ct) = cursor_trail {
                        ct.trigger(from, to, &state.config.cursor_trail);
                    }
                }
            }
            PlatformEffect::ExecShell { script, env } => {
                if !no_manage_windows {
                    spawn_shell_detached(&script, &env);
                }
            }
            PlatformEffect::ExecProcess { program, args, env } => {
                if !no_manage_windows {
                    spawn_process_detached(&program, &args, &env);
                }
            }
            PlatformEffect::SetVolume { action, .. } => {
                if !no_manage_windows {
                    let _ = execute_volume(action);
                }
            }
            PlatformEffect::SetStartAtLogin(enabled) => {
                if !no_manage_windows {
                    let _ = set_start_at_login(enabled);
                }
            }
            PlatformEffect::TrayStateChanged { .. } => {}
            PlatformEffect::EmitEvent(ev) => {
                subscribers.retain(|sub| {
                    if sub.events.contains(&ev.event) {
                        !matches!(
                            sub.tx.try_send(ev.clone()),
                            Err(mpsc::TrySendError::Disconnected(_))
                        )
                    } else {
                        true
                    }
                });
            }
        }
    }

    if !no_manage_windows {
        for wid in unparked_shows {
            let has_rect = pending_rects.iter().any(|(w, _)| *w == wid);
            let in_scroll = pending_scrolls
                .iter()
                .any(|(_, items, _, _)| items.iter().any(|i| i.window_id == wid));
            if !has_rect && !in_scroll {
                if let Some(rect) = state
                    .windows
                    .get(&wid)
                    .and_then(|w| w.last_applied_physical_rect.or(w.floating_rect))
                {
                    pending_rects.push((wid, rect));
                } else {
                    ensure_window_onscreen(wid);
                }
            }
        }
        // 0. If switching to an empty workspace, transfer OS foreground to the desktop shell
        //    BEFORE hiding/parking outgoing windows so Windows never bounces foreground to
        //    another monitor's window.
        if deferred_focus_empty {
            focus_empty_workspace();
        }
        // 1. Move newly visible windows on-screen FIRST (and on top during workspace switches)
        //    so the incoming workspace completely covers the outgoing one before it hides/parks.
        let is_workspace_swap =
            !pending_rects.is_empty() && (!pending_parks.is_empty() || !pending_hides.is_empty());
        if !pending_rects.is_empty() {
            for wid in batch_set_window_rects(&pending_rects, is_workspace_swap) {
                if matches!(
                    state.windows.get(&wid).map(|w| w.placement),
                    Some(WindowPlacement::Tiled(_))
                ) {
                    failed_to_tile.push(wid);
                }
            }
        }
        // 2. Wait 1 VSync on workspace swap so DWM presents incoming windows before hiding/parking old.
        if is_workspace_swap {
            dwm_flush();
        }
        // 3. Park off-viewport Niri windows and inactive workspace windows atomically off-screen
        //    past the virtual desktop (keeping WS_VISIBLE & GPU surfaces warm for zero-flash
        //    switches and intact browser single-instance activation), and remove inactive workspace
        //    windows from the taskbar via ITaskbarList::DeleteTab.
        let mut all_parks: Vec<(WindowId, Option<aerospace_core::model::Rect>)> = pending_parks;
        for &wid in &pending_hides {
            all_parks.push((wid, None));
        }
        if !all_parks.is_empty() {
            batch_park_windows_offscreen(&all_parks);
        }
        for &wid in &pending_hides {
            taskbar_delete_tab(wid);
        }
    }

    if let Some(wid) = deferred_focus {
        if !no_manage_windows {
            focus_window(wid);
        }
    }

    if let Some(ref mut b) = border {
        let managed: Vec<WindowId> = state.windows.keys().copied().collect();
        let hidden_or_parked: HashSet<WindowId> = hidden_by_wm
            .iter()
            .chain(parked_niri.iter())
            .copied()
            .collect();
        let wm_fullscreen: HashSet<WindowId> = state
            .windows
            .values()
            .filter(|w| w.is_fullscreen)
            .map(|w| w.id)
            .collect();
        b.sync(
            &managed,
            &hidden_or_parked,
            state.focus.window_id,
            &wm_fullscreen,
            &state.config.focused_border,
            state.enabled,
        );
    }

    if !pending_scrolls.is_empty() && !no_manage_windows {
        let focused_mon_rect = state
            .monitor_slot(state.focus.monitor_id)
            .map(|m| m.info.visible_rect);
        let chosen_idx = pending_scrolls
            .iter()
            .rposition(|(viewport, _, _, _)| {
                focused_mon_rect.is_some_and(|mr| {
                    (viewport.x - mr.x).abs() < 1.0
                        && (viewport.y - mr.y).abs() < 1.0
                        && (viewport.width - mr.width).abs() < 1.0
                        && (viewport.height - mr.height).abs() < 1.0
                })
            })
            .or_else(|| {
                state.focus.window_id.and_then(|fwid| {
                    pending_scrolls
                        .iter()
                        .rposition(|(_, items, _, _)| items.iter().any(|i| i.window_id == fwid))
                })
            })
            .unwrap_or(pending_scrolls.len() - 1);

        for (idx, (viewport, anim_items, hide_after, duration_ms)) in
            pending_scrolls.into_iter().enumerate()
        {
            if idx == chosen_idx {
                if let Some(ref sa) = scroll_animator {
                    tracing::debug!(
                        "animate_scroll count={} hide={} focus={:?}",
                        anim_items.len(),
                        hide_after.len(),
                        state.focus.window_id.map(|w| w.0)
                    );
                    sa.animate(
                        viewport,
                        anim_items,
                        hide_after,
                        state.focus.window_id,
                        duration_ms,
                    );
                    continue;
                }
            }
            for item in anim_items {
                if item.show_first {
                    show_window(item.window_id);
                }
                let _ = set_window_rect(item.window_id, item.to);
            }
            for wid in hide_after {
                park_window_offscreen(wid, viewport);
            }
        }
    }
    if !failed_to_tile.is_empty() && !no_manage_windows {
        for wid in failed_to_tile {
            tracing::info!("Demoting unmanageable/uncapturable window {} to floating", wid.0);
            let _ = execute_command(
                state,
                &CmdArgs::Layout {
                    layouts: vec![LayoutArg::Floating],
                    window_id: Some(wid),
                    workspace: None,
                    root: false,
                    fail_if_noop: false,
                    for_next_detected_window: false,
                },
                &ExecContext::default(),
            );
        }
        state.refresh_model();
        apply_layout(state);
        for eff in state.drain_effects() {
            if let PlatformEffect::SetWindowRect { window_id, rect } = eff {
                let _ = set_window_rect(window_id, rect);
            }
        }
    }
    if tracked_changed && !no_manage_windows {
        let ids: Vec<WindowId> = hidden_by_wm
            .iter()
            .chain(parked_niri.iter())
            .copied()
            .collect();
        let raw_ids: Vec<u64> = ids.iter().map(|w| w.0).collect();
        persist_hidden_windows(&raw_ids);
        let lock = PANIC_HIDDEN_WINDOWS.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut guard) = lock.lock() {
            *guard = ids;
        }
    }
    if !no_manage_windows {
        update_tray_snapshot(build_tray_snapshot(state));
        if let Some(ref wb) = workspace_bar {
            wb.sync(build_workspace_bar_snapshot(state));
        }
    }
}

fn build_workspace_bar_snapshot(state: &WmState) -> WorkspaceBarSnapshot {
    let mut ws_names: Vec<String> = state.workspaces.keys().cloned().collect();
    ws_names.sort_by(|a, b| compare_logical(a, b));

    // Group active/occupied workspaces by monitor with the main monitor always first,
    // followed by secondary monitors in left-to-right order (e.g. `<main> | <secondary>`).
    let mut ordered_monitors: Vec<&aerospace_engine::tree::MonitorSlot> =
        state.monitors.iter().collect();
    ordered_monitors.sort_by_key(|m| (!m.info.is_main, m.info.id));

    let mut monitor_groups: Vec<Vec<String>> = Vec::with_capacity(ordered_monitors.len());
    for mon in &ordered_monitors {
        let group: Vec<String> = ws_names
            .iter()
            .filter(|name| {
                let Some(ws) = state.workspaces.get(name.as_str()) else {
                    return false;
                };
                if ws.monitor_id != mon.info.id {
                    return false;
                }
                state.focus.workspace == **name
                    || mon.visible_workspace == **name
                    || !state.is_workspace_empty(name)
                    || state.config.workspace_bar.show_empty
            })
            .cloned()
            .collect();
        if !group.is_empty() {
            monitor_groups.push(group);
        }
    }

    let monitors = state
        .monitors
        .iter()
        .map(|mon| {
            let mut items = Vec::new();
            for (group_idx, group) in monitor_groups.iter().enumerate() {
                if group_idx > 0 {
                    items.push(WorkspaceBarItem {
                        label: String::new(),
                        workspace_target: None,
                        state: WorkspaceChipState::Separator,
                    });
                }
                for name in group {
                    let is_focused_global = state.focus.workspace == *name;
                    let is_visible_any = state.is_workspace_visible(name);
                    let occupied = !state.is_workspace_empty(name);
                    let chip_state = if is_focused_global {
                        WorkspaceChipState::Focused
                    } else if is_visible_any {
                        WorkspaceChipState::Visible
                    } else if occupied {
                        WorkspaceChipState::Occupied
                    } else {
                        WorkspaceChipState::Empty
                    };
                    items.push(WorkspaceBarItem {
                        label: name.clone(),
                        workspace_target: Some(name.clone()),
                        state: chip_state,
                    });
                }
            }
            if state.focus.monitor_id == mon.info.id {
                if !state.enabled {
                    items.push(WorkspaceBarItem {
                        label: "PAUSED".to_string(),
                        workspace_target: None,
                        state: WorkspaceChipState::ModeBadge,
                    });
                } else if state.active_mode != "main" {
                    items.push(WorkspaceBarItem {
                        label: state.active_mode.to_uppercase(),
                        workspace_target: None,
                        state: WorkspaceChipState::ModeBadge,
                    });
                }
            }
            MonitorBarSpec {
                monitor_id: mon.info.id,
                monitor_rect: mon.info.rect,
                items,
            }
        })
        .collect();

    WorkspaceBarSnapshot {
        enabled: state.enabled,
        config: state.config.workspace_bar.clone(),
        accent_rgb: state.config.focused_border.color,
        monitors,
    }
}

fn build_tray_snapshot(state: &WmState) -> TraySnapshot {
    let mut ws_names: Vec<String> = state.workspaces.keys().cloned().collect();
    ws_names.sort_by(|a, b| compare_logical(a, b));

    let workspaces = ws_names
        .into_iter()
        .map(|name| {
            let is_focused = state.focus.workspace == name;
            let is_visible = state.is_workspace_visible(&name);
            let windows = state
                .workspace_all_windows(&name)
                .into_iter()
                .filter_map(|wid| state.windows.get(&wid))
                .map(|w| TrayWindowEntry {
                    id: w.id,
                    app_name: w.app_name.clone(),
                    title: w.title.clone(),
                    is_focused: state.focus.window_id == Some(w.id),
                })
                .collect();
            TrayWorkspaceEntry {
                name,
                is_focused,
                is_visible,
                windows,
            }
        })
        .collect();

    TraySnapshot {
        focused_workspace: state.focus.workspace.clone(),
        active_mode: state.active_mode.clone(),
        enabled: state.enabled,
        workspaces,
    }
}

fn build_initial_events(state: &WmState, subscribed: &HashSet<String>) -> Vec<WmEvent> {
    let mut out = Vec::new();
    if subscribed.contains("focus-changed") {
        let (app_bundle_id, app_name) = state
            .focus
            .window_id
            .and_then(|wid| state.windows.get(&wid))
            .map(|w| (Some(w.app_bundle_id.clone()), Some(w.app_name.clone())))
            .unwrap_or((None, None));
        out.push(WmEvent {
            event: "focus-changed".to_string(),
            window_id: state.focus.window_id.map(|w| w.0),
            workspace: Some(state.focus.workspace.clone()),
            prev_workspace: None,
            monitor_id: Some(state.focus.monitor_id),
            app_bundle_id,
            app_name,
            mode: None,
            binding: None,
        });
    }
    if subscribed.contains("focused-workspace-changed") {
        out.push(WmEvent {
            event: "focused-workspace-changed".to_string(),
            window_id: None,
            workspace: Some(state.focus.workspace.clone()),
            prev_workspace: state.prev_workspace.clone(),
            monitor_id: Some(state.focus.monitor_id),
            app_bundle_id: None,
            app_name: None,
            mode: None,
            binding: None,
        });
    }
    if subscribed.contains("focused-monitor-changed") {
        out.push(WmEvent {
            event: "focused-monitor-changed".to_string(),
            window_id: None,
            workspace: Some(state.focus.workspace.clone()),
            prev_workspace: None,
            monitor_id: Some(state.focus.monitor_id),
            app_bundle_id: None,
            app_name: None,
            mode: None,
            binding: None,
        });
    }
    if subscribed.contains("mode-changed") {
        out.push(WmEvent {
            event: "mode-changed".to_string(),
            window_id: None,
            workspace: None,
            prev_workspace: None,
            monitor_id: None,
            app_bundle_id: None,
            app_name: None,
            mode: Some(state.active_mode.clone()),
            binding: None,
        });
    }
    out
}

fn start_ipc_server(pipe_name: String, tx: Sender<DaemonMsg>, stop: Arc<AtomicBool>) {
    thread::spawn(move || {
        let listener = PipeListener::new(pipe_name);
        while !stop.load(Ordering::Relaxed) {
            let Ok(mut conn) = listener.accept() else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            let tx_client = tx.clone();
            thread::spawn(move || {
                if conn.server_handshake().is_err() {
                    return;
                }
                while let Ok(req) = conn.read_frame::<ClientRequest>() {
                    if req.args.first().map(|s| s.as_str()) == Some("subscribe") {
                        if let Ok(CmdArgs::Subscribe {
                            events,
                            send_initial,
                        }) = parse_cmd_args(&req.args, ParseOptions::default())
                        {
                            let ev_set: HashSet<String> = events
                                .into_iter()
                                .map(|e: SubscribeEvent| e.as_str().to_string())
                                .collect();
                            let _ = tx_client.send(DaemonMsg::IpcSubscribe {
                                events: ev_set,
                                send_initial,
                                stream: conn,
                            });
                            return;
                        }
                    }
                    let (reply_tx, reply_rx) = mpsc::channel();
                    if tx_client.send(DaemonMsg::IpcRequest { req, reply_tx }).is_err() {
                        break;
                    }
                    let Ok(answer) = reply_rx.recv() else {
                        break;
                    };
                    if conn.write_frame(&answer).is_err() {
                        break;
                    }
                }
            });
        }
    });
}
