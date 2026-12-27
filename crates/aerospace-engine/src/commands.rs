use crate::layout::apply_layout;
use crate::tree::{
    ContainerId, ContainerParent, PlatformEffect, TilingChild, WindowPlacement, WmEvent, WmState,
};
use aerospace_core::command::{
    CallbackKind, CmdArgs, ConfigQueryMode, EnableState, FocusBoundaries, FocusBoundariesAction,
    FocusTarget, LayoutArg, MonitorIdFilter, MonitorTarget, MousePosition, MoveBoundaries,
    MoveBoundariesAction, ResizeDimension, ResizeUnits, SplitArg, TestOperator, ToggleState,
    WorkspaceFilter, WorkspaceTarget,
};
use aerospace_core::config::{
    all_config_keys, major_config_keys, query_config_tree, OnWindowDetectedCondition,
};
use aerospace_core::format::{
    align_rows_with_right_padding, parse_percent_interpolation, FormatVar, StringOrVar,
};
use aerospace_core::model::{
    compare_logical, CardinalDirection, CaseInsensitiveRegex, FocusDirection, Layout, MonitorInfo,
    NextPrev, Orientation, Point, Rect, WindowId,
};
use aerospace_core::shell::{parse_shell_expr, ShellExpr};
use indexmap::IndexMap;

pub const EXIT_OK: i32 = 0;
pub const EXIT_FALSE: i32 = 1;
pub const EXIT_FAIL: i32 = 2;

#[derive(Debug, Clone, Default)]
pub struct ExecContext {
    pub stdin: String,
    pub window_id: Option<WindowId>,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl CommandOutput {
    pub fn ok() -> Self {
        Self {
            exit_code: EXIT_OK,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    pub fn ok_line(line: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_OK,
            stdout: vec![line.into()],
            stderr: Vec::new(),
        }
    }

    pub fn fail(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_FAIL,
            stdout: Vec::new(),
            stderr: vec![msg.into()],
        }
    }

    pub fn merge(&mut self, other: CommandOutput) {
        self.stdout.extend(other.stdout);
        self.stderr.extend(other.stderr);
        self.exit_code = other.exit_code;
    }
}

pub fn execute_shell(state: &mut WmState, expr: &ShellExpr, ctx: &ExecContext) -> CommandOutput {
    match expr {
        ShellExpr::Empty => CommandOutput::ok(),
        ShellExpr::Command(cmd) => {
            let out = execute_command(state, cmd, ctx);
            state.refresh_model();
            out
        }
        ShellExpr::Seq(items) => {
            let mut acc = CommandOutput::ok();
            for item in items {
                let res = execute_shell(state, item, ctx);
                acc.merge(res);
            }
            acc
        }
        ShellExpr::And(items) => {
            let mut acc = CommandOutput::ok();
            for item in items {
                let res = execute_shell(state, item, ctx);
                let code = res.exit_code;
                acc.merge(res);
                if code != EXIT_OK {
                    break;
                }
            }
            acc
        }
        ShellExpr::Or(items) => {
            let mut acc = CommandOutput::ok();
            for item in items {
                let res = execute_shell(state, item, ctx);
                let code = res.exit_code;
                acc.merge(res);
                if code == EXIT_OK {
                    break;
                }
            }
            acc
        }
        ShellExpr::Pipe(items) => {
            let mut cur_stdin = ctx.stdin.clone();
            let mut last_stdout = Vec::new();
            let mut all_stderr = Vec::new();
            let mut rightmost_nonzero = EXIT_OK;
            for item in items {
                let sub_ctx = ExecContext {
                    stdin: cur_stdin,
                    window_id: ctx.window_id,
                    workspace: ctx.workspace.clone(),
                };
                let res = execute_shell(state, item, &sub_ctx);
                if res.exit_code != EXIT_OK {
                    rightmost_nonzero = res.exit_code;
                }
                all_stderr.extend(res.stderr);
                cur_stdin = res.stdout.join("\n");
                last_stdout = res.stdout;
            }
            CommandOutput {
                exit_code: rightmost_nonzero,
                stdout: last_stdout,
                stderr: all_stderr,
            }
        }
    }
}

pub fn run_on_window_detected(state: &mut WmState, window_id: WindowId, is_startup: bool) {
    let callbacks = state.config.on_window_detected.clone();
    for cb in callbacks {
        let matched = match &cb.condition {
            OnWindowDetectedCondition::LegacyTable(m) => {
                let Some(w) = state.windows.get(&window_id) else {
                    return;
                };
                let app_id_ok = m.app_id.as_ref().is_none_or(|id| {
                    w.app_bundle_id.eq_ignore_ascii_case(id)
                        || w.app_exec_path
                            .rsplit(['\\', '/'])
                            .next()
                            .map(|f| f.eq_ignore_ascii_case(id))
                            .unwrap_or(false)
                });
                let app_name_ok = m
                    .app_name_regex_substring
                    .as_ref()
                    .is_none_or(|re| re.is_match(&w.app_name));
                let title_ok = m
                    .window_title_regex_substring
                    .as_ref()
                    .is_none_or(|re| re.is_match(&w.title));
                let ws_ok = m.workspace.as_ref().is_none_or(|ws| w.workspace == *ws);
                let startup_ok = m
                    .during_aerospace_startup
                    .is_none_or(|b| b == is_startup);
                app_id_ok && app_name_ok && title_ok && ws_ok && startup_ok
            }
            OnWindowDetectedCondition::Command(expr) => {
                if expr.is_empty() {
                    true
                } else {
                    let ctx = ExecContext {
                        window_id: Some(window_id),
                        ..ExecContext::default()
                    };
                    execute_shell(state, expr, &ctx).exit_code == EXIT_OK
                }
            }
        };

        if matched {
            let ctx = ExecContext {
                window_id: Some(window_id),
                ..ExecContext::default()
            };
            let _ = execute_shell(state, &cb.run, &ctx);
            if !cb.check_further_callbacks {
                break;
            }
        }
    }
}

pub fn trigger_hotkey(state: &mut WmState, mode: &str, binding_desc: &str) -> CommandOutput {
    let Some(m) = state.config.modes.get(mode) else {
        return CommandOutput::fail(format!("Mode '{mode}' does not exist"));
    };
    let found = m.bindings.values().find(|b| {
        b.description_with_key_notation == binding_desc
            || b.description_with_key_code == binding_desc
    });
    let Some(binding) = found.cloned() else {
        return CommandOutput::fail(format!(
            "Binding '{binding_desc}' does not exist in mode '{mode}'"
        ));
    };
    state.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
        event: "binding-triggered".to_string(),
        window_id: state.focus.window_id.map(|w| w.0),
        workspace: Some(state.focus.workspace.clone()),
        prev_workspace: None,
        monitor_id: Some(state.focus.monitor_id),
        app_bundle_id: None,
        app_name: None,
        mode: Some(mode.to_string()),
        binding: Some(binding.description_with_key_notation.clone()),
    }));
    let out = execute_shell(state, &binding.commands, &ExecContext::default());
    apply_layout(state);
    out
}

fn resolve_target_window(
    state: &WmState,
    flag_wid: Option<WindowId>,
    ctx: &ExecContext,
) -> Result<WindowId, CommandOutput> {
    if let Some(wid) = flag_wid.or(ctx.window_id) {
        if state.windows.contains_key(&wid) {
            return Ok(wid);
        }
        return Err(CommandOutput::fail(format!(
            "Window with id {} does not exist",
            wid.0
        )));
    }
    if let Some(ref ws_name) = ctx.workspace {
        return state
            .most_recent_window_in_workspace(ws_name)
            .ok_or_else(|| CommandOutput::fail(format!("Workspace '{ws_name}' has no windows")));
    }
    state
        .focus
        .window_id
        .filter(|wid| state.windows.contains_key(wid))
        .ok_or_else(|| CommandOutput::fail("No window is focused"))
}

fn resolve_target_workspace(
    state: &WmState,
    flag_ws: Option<&str>,
    ctx: &ExecContext,
) -> String {
    if let Some(ws) = flag_ws {
        return ws.to_string();
    }
    if let Some(wid) = ctx.window_id {
        if let Some(w) = state.windows.get(&wid) {
            return w.workspace.clone();
        }
    }
    if let Some(ref ws) = ctx.workspace {
        return ws.clone();
    }
    state.focus.workspace.clone()
}

pub fn execute_command(state: &mut WmState, cmd: &CmdArgs, ctx: &ExecContext) -> CommandOutput {
    if !state.enabled && !matches!(cmd, CmdArgs::Enable { .. }) {
        return CommandOutput::fail(
            "AeroSpace is currently disabled. Run 'aerospace enable on' to re-enable",
        );
    }

    match cmd {
        CmdArgs::True => CommandOutput::ok(),
        CmdArgs::False => CommandOutput {
            exit_code: EXIT_FALSE,
            ..CommandOutput::default()
        },
        CmdArgs::Enable {
            state: enable_state,
            fail_if_noop,
        } => {
            let target = match enable_state {
                EnableState::On => true,
                EnableState::Off => false,
                EnableState::Toggle => !state.enabled,
            };
            if *fail_if_noop && target == state.enabled {
                return CommandOutput::fail(format!(
                    "AeroSpace is already {}",
                    if target { "enabled" } else { "disabled" }
                ));
            }
            state.enabled = target;
            if target {
                state.active_mode = "main".to_string();
            }
            state.pending_effects.push(PlatformEffect::TrayStateChanged {
                mode: state.active_mode.clone(),
                enabled: state.enabled,
            });
            apply_layout(state);
            CommandOutput::ok()
        }
        CmdArgs::Mode { target } => {
            if !state.config.modes.contains_key(target) {
                return CommandOutput::fail(format!("Mode '{target}' is not defined in config"));
            }
            state.active_mode = target.clone();
            state.pending_effects.push(PlatformEffect::TrayStateChanged {
                mode: target.clone(),
                enabled: state.enabled,
            });
            state.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
                event: "mode-changed".to_string(),
                window_id: None,
                workspace: None,
                prev_workspace: None,
                monitor_id: None,
                app_bundle_id: None,
                app_name: None,
                mode: Some(target.clone()),
                binding: None,
            }));
            if !state.config.on_mode_changed.is_empty() {
                let expr = state.config.on_mode_changed.clone();
                let _ = execute_shell(state, &expr, &ExecContext::default());
            }
            CommandOutput::ok()
        }
        CmdArgs::TriggerBinding { mode, binding } => trigger_hotkey(state, mode, binding),
        CmdArgs::Eval { stdin, expr } => {
            let source = if *stdin {
                ctx.stdin.clone()
            } else {
                expr.clone()
            };
            match parse_shell_expr(&source, false, false) {
                Ok(parsed) => execute_shell(state, &parsed, ctx),
                Err(e) => CommandOutput::fail(e),
            }
        }
        CmdArgs::ExecAndForget { script } => {
            let mut env = state.config.exec_config.env_variables.clone();
            if let Some(wid) = ctx.window_id.or(state.focus.window_id) {
                env.insert("AEROSPACE_WINDOW_ID".to_string(), wid.0.to_string());
            }
            env.insert(
                "AEROSPACE_FOCUSED_WORKSPACE".to_string(),
                state.focus.workspace.clone(),
            );
            state.pending_effects.push(PlatformEffect::ExecShell {
                script: script.clone(),
                env,
            });
            CommandOutput::ok()
        }
        CmdArgs::Volume { no_gui, action } => {
            state.pending_effects.push(PlatformEffect::SetVolume {
                action: *action,
                no_gui: *no_gui,
            });
            CommandOutput::ok()
        }
        CmdArgs::Workspace {
            auto_back_and_forth,
            wrap_around,
            fail_if_noop,
            explicit_stdin,
            target,
        } => exec_workspace(
            state,
            target,
            *auto_back_and_forth,
            *wrap_around,
            *fail_if_noop,
            *explicit_stdin,
            ctx,
        ),
        CmdArgs::WorkspaceBackAndForth => {
            if let Some(prev) = state.prev_workspace.clone() {
                state.set_focus(prev, None);
                CommandOutput::ok()
            } else {
                CommandOutput::fail("No previous workspace")
            }
        }
        CmdArgs::FocusBackAndForth => {
            if let Some(prev) = state.prev_focus.clone() {
                state.set_focus(prev.workspace, prev.window_id);
                CommandOutput::ok()
            } else {
                CommandOutput::fail("No previous focus")
            }
        }
        CmdArgs::SummonWorkspace {
            workspace,
            fail_if_noop,
        } => {
            let ws_name = workspace.as_str().to_string();
            let cur_mon = state.focus.monitor_id;
            if *fail_if_noop
                && state
                    .monitor_slot(cur_mon)
                    .map(|m| m.visible_workspace == ws_name)
                    .unwrap_or(false)
            {
                return CommandOutput::fail(format!(
                    "Workspace '{ws_name}' is already visible on the focused monitor"
                ));
            }
            match state.set_visible_workspace(cur_mon, &ws_name) {
                Ok(()) => {
                    state.set_focus(ws_name, None);
                    CommandOutput::ok()
                }
                Err(e) => CommandOutput::fail(e),
            }
        }
        CmdArgs::MoveNodeToWorkspace {
            wrap_around,
            fail_if_noop,
            window_id,
            focus_follows_window,
            explicit_stdin,
            target,
        } => exec_move_node_to_workspace(
            state,
            target,
            *window_id,
            *wrap_around,
            *fail_if_noop,
            *focus_follows_window,
            *explicit_stdin,
            ctx,
        ),
        CmdArgs::Focus {
            target,
            ignore_floating,
            boundaries,
            boundaries_action,
            fail_if_fullscreen,
            fail_if_macos_native_fullscreen: _,
        } => exec_focus(
            state,
            target,
            *ignore_floating,
            *boundaries,
            *boundaries_action,
            *fail_if_fullscreen,
        ),
        CmdArgs::Move {
            direction,
            window_id,
            boundaries,
            boundaries_action,
            fail_if_fullscreen,
            fail_if_macos_native_fullscreen: _,
        } => exec_move(
            state,
            *direction,
            *window_id,
            *boundaries,
            *boundaries_action,
            *fail_if_fullscreen,
            ctx,
        ),
        CmdArgs::Swap {
            direction,
            swap_focus,
            wrap_around,
            window_id,
        } => exec_swap(state, *direction, *swap_focus, *wrap_around, *window_id, ctx),
        CmdArgs::JoinWith {
            direction,
            window_id,
        } => exec_join_with(state, *direction, *window_id, ctx),
        CmdArgs::Split { split, window_id } => exec_split(state, *split, *window_id, ctx),
        CmdArgs::Resize {
            dimension,
            units,
            window_id,
        } => exec_resize(state, *dimension, *units, *window_id, ctx),
        CmdArgs::BalanceSizes { workspace } => {
            let ws_name = resolve_target_workspace(state, workspace.as_ref().map(|w| w.as_str()), ctx);
            if let Some(ws) = state.workspaces.get(&ws_name).cloned() {
                balance_container(state, ws.root_container);
            }
            CommandOutput::ok()
        }
        CmdArgs::FlattenWorkspaceTree { workspace } => {
            let ws_name = resolve_target_workspace(state, workspace.as_ref().map(|w| w.as_str()), ctx);
            flatten_workspace_into_root(state, &ws_name);
            CommandOutput::ok()
        }
        CmdArgs::Layout {
            layouts,
            window_id,
            workspace,
            root,
            fail_if_noop,
            for_next_detected_window,
        } => exec_layout(
            state,
            layouts,
            *window_id,
            workspace.as_ref().map(|w| w.as_str()),
            *root,
            *fail_if_noop,
            *for_next_detected_window,
            ctx,
        ),
        CmdArgs::Fullscreen {
            state: toggle_state,
            no_outer_gaps: _,
            fail_if_noop,
            window_id,
        }
        | CmdArgs::MacosNativeFullscreen {
            state: toggle_state,
            fail_if_noop,
            window_id,
        } => {
            let no_outer_gaps = match cmd {
                CmdArgs::Fullscreen { no_outer_gaps, .. } => *no_outer_gaps,
                _ => true,
            };
            let wid = match resolve_target_window(state, *window_id, ctx) {
                Ok(id) => id,
                Err(e) => return e,
            };
            let cur = state.windows[&wid].is_fullscreen;
            let target = match toggle_state {
                ToggleState::On => true,
                ToggleState::Off => false,
                ToggleState::Toggle => !cur,
            };
            if *fail_if_noop && target == cur {
                return CommandOutput::fail("Fullscreen state unchanged");
            }
            if let Some(w) = state.windows.get_mut(&wid) {
                w.is_fullscreen = target;
                w.no_outer_gaps_in_fullscreen = if target { no_outer_gaps } else { false };
            }
            state.mark_window_mru(wid);
            CommandOutput::ok()
        }
        CmdArgs::MacosNativeMinimize { window_id } => {
            let wid = match resolve_target_window(state, *window_id, ctx) {
                Ok(id) => id,
                Err(e) => return e,
            };
            state.update_window_metadata(wid, None, None, Some(true));
            CommandOutput::ok()
        }
        CmdArgs::Close {
            quit_if_last_window,
            window_id,
        } => {
            let wid = match resolve_target_window(state, *window_id, ctx) {
                Ok(id) => id,
                Err(e) => return e,
            };
            state.pending_effects.push(PlatformEffect::CloseWindow {
                window_id: wid,
                quit_if_last: *quit_if_last_window,
            });
            CommandOutput::ok()
        }
        CmdArgs::CloseAllWindowsButCurrent {
            quit_if_last_window,
        } => {
            let cur = state.focus.window_id;
            let ws = state.focus.workspace.clone();
            for wid in state.workspace_all_windows(&ws) {
                if Some(wid) != cur {
                    state.pending_effects.push(PlatformEffect::CloseWindow {
                        window_id: wid,
                        quit_if_last: *quit_if_last_window,
                    });
                }
            }
            CommandOutput::ok()
        }
        CmdArgs::FocusMonitor {
            wrap_around,
            target,
        } => {
            let Some(mon_id) = resolve_monitor_target(state, target, state.focus.monitor_id, *wrap_around) else {
                return CommandOutput::fail("No matching monitor found");
            };
            let ws = state.monitor_slot(mon_id).unwrap().visible_workspace.clone();
            state.set_focus(ws, None);
            CommandOutput::ok()
        }
        CmdArgs::MoveWorkspaceToMonitor {
            wrap_around,
            workspace,
            target,
        } => {
            let ws_name = resolve_target_workspace(state, workspace.as_ref().map(|w| w.as_str()), ctx);
            state.ensure_workspace(&ws_name, None);
            let src_mon = state.workspaces[&ws_name].monitor_id;
            let Some(dst_mon) = resolve_monitor_target(state, target, src_mon, *wrap_around) else {
                return CommandOutput::fail("No matching target monitor found");
            };
            match state.set_visible_workspace(dst_mon, &ws_name) {
                Ok(()) => {
                    if state.focus.workspace == ws_name {
                        state.set_focus(ws_name, state.focus.window_id);
                    }
                    CommandOutput::ok()
                }
                Err(e) => CommandOutput::fail(e),
            }
        }
        CmdArgs::MoveNodeToMonitor {
            wrap_around,
            window_id,
            focus_follows_window,
            fail_if_noop,
            target,
        } => {
            let wid = match resolve_target_window(state, *window_id, ctx) {
                Ok(id) => id,
                Err(e) => return e,
            };
            let src_ws = state.windows[&wid].workspace.clone();
            let src_mon = state.workspaces[&src_ws].monitor_id;
            let Some(dst_mon) = resolve_monitor_target(state, target, src_mon, *wrap_around) else {
                return CommandOutput::fail("No matching target monitor found");
            };
            if dst_mon == src_mon {
                return if *fail_if_noop {
                    CommandOutput::fail("Window is already on target monitor")
                } else {
                    CommandOutput::ok()
                };
            }
            let dst_ws = state.monitor_slot(dst_mon).unwrap().visible_workspace.clone();
            move_window_to_workspace_internal(state, wid, &dst_ws, None);
            if *focus_follows_window {
                state.set_focus(dst_ws, Some(wid));
            }
            CommandOutput::ok()
        }
        CmdArgs::MoveMouse {
            position,
            fail_if_noop,
        } => {
            if matches!(
                position,
                MousePosition::WindowLazyCenter | MousePosition::WindowForceCenter
            ) {
                if let Some(wid) = state.focus.window_id {
                    let mon_rect = state
                        .monitor_slot(state.focus.monitor_id)
                        .map(|m| m.info.rect);
                    let needs_relayout = state.window_is_in_focus_sensitive_layout(wid)
                        || state.windows.get(&wid).is_some_and(|w| {
                            match w.last_applied_physical_rect.or(w.floating_rect) {
                                None => true,
                                Some(r) => mon_rect.is_some_and(|mr| !mr.contains(r.center())),
                            }
                        });
                    if needs_relayout {
                        apply_layout(state);
                    }
                }
            }
            let rect = match position {
                MousePosition::MonitorLazyCenter | MousePosition::MonitorForceCenter => state
                    .monitor_slot(state.focus.monitor_id)
                    .map(|m| m.info.visible_rect),
                MousePosition::WindowLazyCenter | MousePosition::WindowForceCenter => state
                    .focus
                    .window_id
                    .and_then(|wid| state.windows.get(&wid))
                    .and_then(|w| w.last_applied_physical_rect.or(w.floating_rect)),
            };
            let Some(rect) = rect else {
                return CommandOutput::fail("No target geometry for move-mouse");
            };
            let lazy = matches!(
                position,
                MousePosition::MonitorLazyCenter | MousePosition::WindowLazyCenter
            );
            if lazy && rect.contains(state.mouse_position) {
                return if *fail_if_noop {
                    CommandOutput::fail("Mouse is already inside target rect")
                } else {
                    CommandOutput::ok()
                };
            }
            let from = state.mouse_position;
            let center = rect.center();
            state.mouse_position = center;
            state
                .pending_effects
                .push(PlatformEffect::MoveMouse { from, to: center });
            CommandOutput::ok()
        }
        CmdArgs::Echo {
            stderr,
            window_id,
            args,
        } => {
            let wid = (*window_id).or(ctx.window_id).or(state.focus.window_id);
            let mut rendered_args = Vec::with_capacity(args.len());
            for raw in args {
                let parts = parse_percent_interpolation(raw).unwrap_or_default();
                let mut s = String::new();
                for p in parts {
                    match p {
                        StringOrVar::Literal(lit) => s.push_str(&lit),
                        StringOrVar::Var(name) => {
                            if let Some(var) = FormatVar::parse(&name) {
                                s.push_str(&eval_format_var_for_window(state, wid, &var));
                            }
                        }
                    }
                }
                rendered_args.push(s);
            }
            let line = rendered_args.join(" ");
            if *stderr {
                CommandOutput {
                    exit_code: EXIT_OK,
                    stdout: Vec::new(),
                    stderr: vec![line],
                }
            } else {
                CommandOutput::ok_line(line)
            }
        }
        CmdArgs::Test {
            negated,
            lhs,
            operator,
            rhs,
        } => {
            let wid = ctx.window_id.or(state.focus.window_id);
            let actual = eval_format_var_for_window(state, wid, lhs);
            let matched = match operator {
                TestOperator::Equals => actual == *rhs,
                TestOperator::RegexMatch => match CaseInsensitiveRegex::new(rhs) {
                    Ok(re) => re.is_match(&actual),
                    Err(e) => return CommandOutput::fail(e),
                },
            };
            let result = if *negated { !matched } else { matched };
            CommandOutput {
                exit_code: if result { EXIT_OK } else { EXIT_FALSE },
                ..CommandOutput::default()
            }
        }
        CmdArgs::RunCallback {
            callback,
            for_every_window,
            window_id,
        } => match callback {
            CallbackKind::OnWindowDetected => {
                if *for_every_window {
                    let ids: Vec<WindowId> = state.windows.keys().copied().collect();
                    for wid in ids {
                        run_on_window_detected(state, wid, false);
                    }
                } else {
                    match resolve_target_window(state, *window_id, ctx) {
                        Ok(wid) => run_on_window_detected(state, wid, false),
                        Err(e) => return e,
                    }
                }
                CommandOutput::ok()
            }
            CallbackKind::OnFocusChanged => {
                let expr = state.config.on_focus_changed.clone();
                execute_shell(state, &expr, ctx)
            }
            CallbackKind::OnFocusedMonitorChanged => {
                let expr = state.config.on_focused_monitor_changed.clone();
                execute_shell(state, &expr, ctx)
            }
        },
        CmdArgs::ListModes {
            count,
            current,
            json,
        } => {
            let modes: Vec<String> = if *current {
                vec![state.active_mode.clone()]
            } else {
                state.config.modes.keys().cloned().collect()
            };
            if *count {
                CommandOutput::ok_line(modes.len().to_string())
            } else if *json {
                let arr: Vec<serde_json::Value> = modes
                    .into_iter()
                    .map(|m| serde_json::json!({ "mode-id": m }))
                    .collect();
                CommandOutput::ok_line(serde_json::to_string(&arr).unwrap())
            } else {
                CommandOutput {
                    exit_code: EXIT_OK,
                    stdout: modes,
                    stderr: Vec::new(),
                }
            }
        }
        CmdArgs::ListExecEnvVars => {
            let lines: Vec<String> = state
                .config
                .exec_config
                .env_variables
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            CommandOutput {
                exit_code: EXIT_OK,
                stdout: lines,
                stderr: Vec::new(),
            }
        }
        CmdArgs::ListMonitors {
            focused,
            mouse,
            format,
            count,
            json,
        } => {
            let mouse_mon_id = state
                .monitors
                .iter()
                .find(|m| m.info.rect.contains(state.mouse_position))
                .map(|m| m.info.id);
            let filtered: Vec<&MonitorInfo> = state
                .monitors
                .iter()
                .map(|m| &m.info)
                .filter(|m| {
                    if let Some(f) = focused {
                        if (m.id == state.focus.monitor_id) != *f {
                            return false;
                        }
                    }
                    if let Some(ms) = mouse {
                        if (Some(m.id) == mouse_mon_id) != *ms {
                            return false;
                        }
                    }
                    true
                })
                .collect();
            if *count {
                return CommandOutput::ok_line(filtered.len().to_string());
            }
            format_entities(format, *json, &filtered, |m, var| {
                eval_monitor_var(m, var)
            })
        }
        CmdArgs::ListWorkspaces {
            all,
            focused,
            visible,
            empty,
            monitors,
            format,
            count,
            json,
        } => {
            let allowed_monitors = resolve_monitor_id_filters(state, monitors);
            let mut ws_names: Vec<String> = if *focused {
                vec![state.focus.workspace.clone()]
            } else {
                state
                    .workspaces
                    .values()
                    .filter(|ws| {
                        if *all {
                            return true;
                        }
                        if !allowed_monitors.is_empty() && !allowed_monitors.contains(&ws.monitor_id) {
                            return false;
                        }
                        if let Some(v) = visible {
                            if state.is_workspace_visible(&ws.name) != *v {
                                return false;
                            }
                        }
                        if let Some(e) = empty {
                            if state.is_workspace_empty(&ws.name) != *e {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|ws| ws.name.clone())
                    .collect()
            };
            ws_names.sort_by(|a, b| compare_logical(a, b));
            if *count {
                return CommandOutput::ok_line(ws_names.len().to_string());
            }
            format_entities(format, *json, &ws_names, |ws_name, var| {
                eval_workspace_var(state, ws_name, var)
            })
        }
        CmdArgs::ListWindows {
            all,
            focused,
            monitors,
            workspaces,
            pid,
            app_bundle_id,
            format,
            count,
            json,
        } => {
            let allowed_monitors = resolve_monitor_id_filters(state, monitors);
            let allowed_ws: Vec<String> = workspaces
                .iter()
                .flat_map(|f| match f {
                    WorkspaceFilter::Focused => vec![state.focus.workspace.clone()],
                    WorkspaceFilter::Visible => state
                        .monitors
                        .iter()
                        .map(|m| m.visible_workspace.clone())
                        .collect(),
                    WorkspaceFilter::Name(n) => vec![n.as_str().to_string()],
                })
                .collect();

            let win_ids: Vec<WindowId> = if *focused {
                state.focus.window_id.into_iter().collect()
            } else {
                state
                    .windows
                    .values()
                    .filter(|w| {
                        if *all {
                            return true;
                        }
                        if !allowed_monitors.is_empty() {
                            let mon = state
                                .workspaces
                                .get(&w.workspace)
                                .map(|ws| ws.monitor_id)
                                .unwrap_or(0);
                            if !allowed_monitors.contains(&mon) {
                                return false;
                            }
                        }
                        if !allowed_ws.is_empty() && !allowed_ws.contains(&w.workspace) {
                            return false;
                        }
                        if let Some(p) = pid {
                            if w.app_pid != *p {
                                return false;
                            }
                        }
                        if let Some(ref bid) = app_bundle_id {
                            if !w.app_bundle_id.eq_ignore_ascii_case(bid) {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|w| w.id)
                    .collect()
            };
            if *count {
                return CommandOutput::ok_line(win_ids.len().to_string());
            }
            format_entities(format, *json, &win_ids, |&wid, var| {
                eval_format_var_for_window(state, Some(wid), var)
            })
        }
        CmdArgs::ListApps {
            macos_native_hidden: _,
            format,
            count,
            json,
        } => {
            let mut apps: IndexMap<i32, (String, String, String)> = IndexMap::new();
            for w in state.windows.values() {
                apps.entry(w.app_pid).or_insert_with(|| {
                    (
                        w.app_bundle_id.clone(),
                        w.app_name.clone(),
                        w.app_exec_path.clone(),
                    )
                });
            }
            let items: Vec<(i32, String, String, String)> = apps
                .into_iter()
                .map(|(pid, (bid, name, exec))| (pid, bid, name, exec))
                .collect();
            if *count {
                return CommandOutput::ok_line(items.len().to_string());
            }
            format_entities(format, *json, &items, |(pid, bid, name, exec), var| {
                match var {
                    FormatVar::AppPid => pid.to_string(),
                    FormatVar::AppBundleId => bid.clone(),
                    FormatVar::AppName => name.clone(),
                    FormatVar::AppExecPath => exec.clone(),
                    FormatVar::AppBundlePath => exec.clone(),
                    FormatVar::Newline => "\n".to_string(),
                    FormatVar::Tab => "\t".to_string(),
                    _ => String::new(),
                }
            })
        }
        CmdArgs::Config { mode, keys, json } => match mode {
            ConfigQueryMode::ConfigPath => CommandOutput::ok_line(
                state
                    .config_path
                    .clone()
                    .unwrap_or_else(|| "<bundled default-config.toml>".to_string()),
            ),
            ConfigQueryMode::MajorKeys => CommandOutput {
                exit_code: EXIT_OK,
                stdout: major_config_keys().into_iter().map(String::from).collect(),
                stderr: Vec::new(),
            },
            ConfigQueryMode::AllKeys => CommandOutput {
                exit_code: EXIT_OK,
                stdout: all_config_keys(&state.config),
                stderr: Vec::new(),
            },
            ConfigQueryMode::Get(path) => {
                let tree = query_config_tree(&state.config);
                let mut cur = &tree;
                for seg in path.split('.') {
                    match cur.get(seg) {
                        Some(next) => cur = next,
                        None => return CommandOutput::fail(format!("Config key '{path}' not found")),
                    }
                }
                if *keys {
                    if let Some(obj) = cur.as_object() {
                        let out_keys: Vec<String> = obj.keys().cloned().collect();
                        if *json {
                            return CommandOutput::ok_line(serde_json::to_string(&out_keys).unwrap());
                        }
                        return CommandOutput {
                            exit_code: EXIT_OK,
                            stdout: out_keys,
                            stderr: Vec::new(),
                        };
                    }
                    return CommandOutput::fail(format!("'{path}' is not a map"));
                }
                if *json {
                    return CommandOutput::ok_line(serde_json::to_string(cur).unwrap());
                }
                match cur {
                    serde_json::Value::String(s) => CommandOutput::ok_line(s.clone()),
                    serde_json::Value::Array(arr) => CommandOutput {
                        exit_code: EXIT_OK,
                        stdout: arr
                            .iter()
                            .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
                            .collect(),
                        stderr: Vec::new(),
                    },
                    serde_json::Value::Object(map) => CommandOutput {
                        exit_code: EXIT_OK,
                        stdout: map.iter().map(|(k, v)| format!("{k} = {v}")).collect(),
                        stderr: Vec::new(),
                    },
                    other => CommandOutput::ok_line(other.to_string()),
                }
            }
        },
        CmdArgs::DebugWindows { window_id } => {
            let wid = match resolve_target_window(state, *window_id, ctx) {
                Ok(id) => id,
                Err(e) => return e,
            };
            let w = &state.windows[&wid];
            CommandOutput {
                exit_code: EXIT_OK,
                stdout: vec![
                    format!("window-id: {}", w.id.0),
                    format!("app-bundle-id: {}", w.app_bundle_id),
                    format!("app-name: {}", w.app_name),
                    format!("app-pid: {}", w.app_pid),
                    format!("app-exec-path: {}", w.app_exec_path),
                    format!("window-title: {}", w.title),
                    format!("workspace: {}", w.workspace),
                    format!("placement: {:?}", w.placement),
                    format!("is-fullscreen: {}", w.is_fullscreen),
                ],
                stderr: Vec::new(),
            }
        }
        CmdArgs::ReloadConfig { .. } | CmdArgs::Subscribe { .. } => {
            // Handled at the daemon boundary (which owns disk/pipe access).
            CommandOutput::ok()
        }
    }
}

fn exec_workspace(
    state: &mut WmState,
    target: &WorkspaceTarget,
    auto_back_and_forth: bool,
    wrap_around: bool,
    fail_if_noop: bool,
    explicit_stdin: Option<bool>,
    ctx: &ExecContext,
) -> CommandOutput {
    let dest = match target {
        WorkspaceTarget::Direct(name) => {
            let n = name.as_str();
            if n == state.focus.workspace {
                if auto_back_and_forth {
                    if let Some(prev) = state.prev_workspace.clone() {
                        prev
                    } else {
                        return CommandOutput::ok();
                    }
                } else if fail_if_noop {
                    return CommandOutput::fail(format!("Already on workspace '{n}'"));
                } else {
                    return CommandOutput::ok();
                }
            } else {
                n.to_string()
            }
        }
        WorkspaceTarget::Relative(np) => {
            let list = workspace_cycle_list(state, explicit_stdin, ctx);
            match step_list(&list, &state.focus.workspace, *np, wrap_around) {
                Some(ws) => ws,
                None => return CommandOutput::ok(),
            }
        }
    };
    state.set_focus(dest, None);
    CommandOutput::ok()
}

#[allow(clippy::too_many_arguments)]
fn exec_move_node_to_workspace(
    state: &mut WmState,
    target: &WorkspaceTarget,
    flag_wid: Option<WindowId>,
    wrap_around: bool,
    fail_if_noop: bool,
    focus_follows_window: bool,
    explicit_stdin: Option<bool>,
    ctx: &ExecContext,
) -> CommandOutput {
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let cur_ws = state.windows[&wid].workspace.clone();
    let dest = match target {
        WorkspaceTarget::Direct(name) => name.as_str().to_string(),
        WorkspaceTarget::Relative(np) => {
            let list = workspace_cycle_list(state, explicit_stdin, ctx);
            match step_list(&list, &cur_ws, *np, wrap_around) {
                Some(ws) => ws,
                None => return CommandOutput::ok(),
            }
        }
    };
    if dest == cur_ws {
        return if fail_if_noop {
            CommandOutput::fail(format!("Window is already on workspace '{dest}'"))
        } else {
            CommandOutput::ok()
        };
    }
    move_window_to_workspace_internal(state, wid, &dest, None);
    if focus_follows_window {
        state.set_focus(dest, Some(wid));
    } else if state.focus.window_id == Some(wid) {
        state.focus.window_id = state.most_recent_window_in_workspace(&cur_ws);
        if let Some(next) = state.focus.window_id {
            state.pending_effects.push(PlatformEffect::FocusWindow { window_id: next });
        }
    }
    CommandOutput::ok()
}

fn move_window_to_workspace_internal(
    state: &mut WmState,
    wid: WindowId,
    dest_ws: &str,
    insert_index: Option<usize>,
) {
    let Some(w) = state.windows.get(&wid).cloned() else {
        return;
    };
    let old_ws = w.workspace.clone();
    if let Some(src_mon) = state.workspaces.get(&old_ws).map(|ws| ws.monitor_id) {
        state.ensure_workspace_on_monitor(dest_ws, src_mon);
    } else {
        state.ensure_workspace(dest_ws, None);
    }
    match w.placement {
        WindowPlacement::Tiled(old_cid) => {
            if let Some(c) = state.containers.get_mut(&old_cid) {
                c.remove_child(TilingChild::Window(wid));
            }
            let new_root = state.workspaces[dest_ws].root_container;
            state
                .containers
                .get_mut(&new_root)
                .unwrap()
                .insert_child(TilingChild::Window(wid), insert_index, None);
            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.workspace = dest_ws.to_string();
                w_mut.placement = WindowPlacement::Tiled(new_root);
            }
        }
        WindowPlacement::Floating => {
            if let Some(ws) = state.workspaces.get_mut(&old_ws) {
                ws.floating_windows.retain(|&id| id != wid);
            }
            state
                .workspaces
                .get_mut(dest_ws)
                .unwrap()
                .floating_windows
                .push(wid);
            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.workspace = dest_ws.to_string();
            }
        }
        WindowPlacement::Minimized(_) => {
            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.workspace = dest_ws.to_string();
            }
        }
    }
    if let Some(old_ws_state) = state.workspaces.get_mut(&old_ws) {
        if old_ws_state.mru_window == Some(wid) {
            old_ws_state.mru_window = None;
        }
    }
    state.mark_window_mru(wid);
}

fn workspace_cycle_list(
    state: &WmState,
    explicit_stdin: Option<bool>,
    ctx: &ExecContext,
) -> Vec<String> {
    if explicit_stdin == Some(true) {
        return ctx
            .stdin
            .split_whitespace()
            .map(String::from)
            .collect();
    }
    let mon_id = state.focus.monitor_id;
    let mut names: Vec<String> = state
        .workspaces
        .values()
        .filter(|w| w.monitor_id == mon_id)
        .map(|w| w.name.clone())
        .collect();
    names.sort_by(|a, b| compare_logical(a, b));
    names
}

fn step_list(list: &[String], current: &str, dir: NextPrev, wrap: bool) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let pos = list.iter().position(|x| x == current);
    let next_idx = match (pos, dir) {
        (Some(i), NextPrev::Next) => {
            if i + 1 < list.len() {
                i + 1
            } else if wrap {
                0
            } else {
                return None;
            }
        }
        (Some(i), NextPrev::Prev) => {
            if i > 0 {
                i - 1
            } else if wrap {
                list.len() - 1
            } else {
                return None;
            }
        }
        (None, _) => 0,
    };
    list.get(next_idx).cloned()
}

fn exec_focus(
    state: &mut WmState,
    target: &FocusTarget,
    ignore_floating: bool,
    boundaries: FocusBoundaries,
    boundaries_action: FocusBoundariesAction,
    fail_if_fullscreen: bool,
) -> CommandOutput {
    match target {
        FocusTarget::WindowId(wid) => {
            let Some(w) = state.windows.get(wid) else {
                return CommandOutput::fail(format!("Window {} not found", wid.0));
            };
            let ws = w.workspace.clone();
            state.set_focus(ws, Some(*wid));
            CommandOutput::ok()
        }
        FocusTarget::DfsIndex(idx) => {
            let leaves = workspace_focus_windows_dfs(state, &state.focus.workspace, ignore_floating);
            let Some(&wid) = leaves.get(*idx as usize) else {
                return CommandOutput::fail(format!("No window at DFS index {idx}"));
            };
            let ws = state.focus.workspace.clone();
            state.set_focus(ws, Some(wid));
            CommandOutput::ok()
        }
        FocusTarget::Direction(FocusDirection::DfsNext | FocusDirection::DfsPrev) => {
            let leaves = workspace_focus_windows_dfs(state, &state.focus.workspace, ignore_floating);
            if leaves.is_empty() {
                return CommandOutput::ok();
            }
            let cur_idx = state
                .focus
                .window_id
                .and_then(|wid| leaves.iter().position(|&id| id == wid));
            let is_next = matches!(target, FocusTarget::Direction(FocusDirection::DfsNext));
            let next_idx = match (cur_idx, is_next) {
                (Some(i), true) if i + 1 < leaves.len() => Some(i + 1),
                (Some(i), false) if i > 0 => Some(i - 1),
                (Some(_), true)
                    if boundaries_action == FocusBoundariesAction::WrapAroundTheWorkspace =>
                {
                    Some(0)
                }
                (Some(_), false)
                    if boundaries_action == FocusBoundariesAction::WrapAroundTheWorkspace =>
                {
                    Some(leaves.len() - 1)
                }
                (None, _) => Some(0),
                _ => None,
            };
            match next_idx {
                Some(i) => {
                    let ws = state.focus.workspace.clone();
                    state.set_focus(ws, Some(leaves[i]));
                    CommandOutput::ok()
                }
                None => {
                    if boundaries_action == FocusBoundariesAction::Fail {
                        CommandOutput::fail("Reached workspace DFS boundary")
                    } else {
                        CommandOutput::ok()
                    }
                }
            }
        }
        FocusTarget::Direction(FocusDirection::Cardinal(dir)) => {
            let Some(cur_wid) = state.focus.window_id else {
                return CommandOutput::ok();
            };
            if fail_if_fullscreen && state.windows[&cur_wid].is_fullscreen {
                return CommandOutput::fail("Focused window is fullscreen");
            }
            if let Some(target_wid) = find_neighbor_window(state, cur_wid, *dir, ignore_floating) {
                let ws = state.focus.workspace.clone();
                state.set_focus(ws, Some(target_wid));
                return CommandOutput::ok();
            }
            // Boundary reached.
            if boundaries == FocusBoundaries::AllMonitorsOuterFrame {
                let wrap = boundaries_action == FocusBoundariesAction::WrapAroundAllMonitors;
                if let Some(mon_id) = resolve_monitor_target(
                    state,
                    &MonitorTarget::Directional(*dir),
                    state.focus.monitor_id,
                    wrap,
                ) {
                    let ws = state.monitor_slot(mon_id).unwrap().visible_workspace.clone();
                    let snap_win =
                        find_workspace_snap_window(state, &ws, dir.opposite(), ignore_floating);
                    state.set_focus(ws, snap_win);
                    return CommandOutput::ok();
                }
            }
            match boundaries_action {
                FocusBoundariesAction::Stop => CommandOutput::ok(),
                FocusBoundariesAction::Fail => CommandOutput::fail("Reached focus boundary"),
                FocusBoundariesAction::WrapAroundTheWorkspace
                | FocusBoundariesAction::WrapAroundAllMonitors => {
                    let ws = state.focus.workspace.clone();
                    if let Some(wrapped) =
                        find_workspace_snap_window(state, &ws, dir.opposite(), ignore_floating)
                    {
                        state.set_focus(ws, Some(wrapped));
                    }
                    CommandOutput::ok()
                }
            }
        }
    }
}

fn workspace_focus_windows_dfs(
    state: &WmState,
    ws_name: &str,
    ignore_floating: bool,
) -> Vec<WindowId> {
    if ignore_floating {
        state.workspace_tiled_windows_dfs(ws_name)
    } else {
        state.workspace_all_windows(ws_name)
    }
}

fn window_focus_rect(state: &WmState, wid: WindowId) -> Option<Rect> {
    let w = state.windows.get(&wid)?;
    w.last_applied_physical_rect.or(w.floating_rect)
}

fn directional_deltas(from: Point, to: Point, dir: CardinalDirection) -> (f64, f64) {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    match dir {
        CardinalDirection::Left => (-dx, dy.abs()),
        CardinalDirection::Right => (dx, dy.abs()),
        CardinalDirection::Up => (-dy, dx.abs()),
        CardinalDirection::Down => (dy, dx.abs()),
    }
}

fn find_spatial_candidate(
    state: &WmState,
    from_center: Point,
    candidates: &[WindowId],
    exclude: WindowId,
    dir: CardinalDirection,
) -> Option<(WindowId, f64)> {
    let mut best: Option<(WindowId, f64, f64)> = None;
    for &cid in candidates {
        if cid == exclude {
            continue;
        }
        let Some(rect) = window_focus_rect(state, cid) else {
            continue;
        };
        let (primary, perp) = directional_deltas(from_center, rect.center(), dir);
        if primary <= 1.0 || perp > primary * 2.0 {
            continue;
        }
        let score = primary + perp * 0.5;
        if best.is_none_or(|(_, _, best_score)| score < best_score) {
            best = Some((cid, primary, score));
        }
    }
    best.map(|(wid, primary, _)| (wid, primary))
}

fn rect_protrudes_in_direction(enclosing: Rect, inner: Rect, dir: CardinalDirection) -> bool {
    const EPS: f64 = 1.0;
    match dir {
        CardinalDirection::Left => enclosing.min_x() < inner.min_x() - EPS,
        CardinalDirection::Right => enclosing.max_x() > inner.max_x() + EPS,
        CardinalDirection::Up => enclosing.min_y() < inner.min_y() - EPS,
        CardinalDirection::Down => enclosing.max_y() > inner.max_y() + EPS,
    }
}

fn find_co_centered_candidate(
    state: &WmState,
    from_center: Point,
    candidates: &[WindowId],
    exclude: WindowId,
) -> Option<WindowId> {
    const CO_CENTER_EPS: f64 = 32.0;
    let mut best: Option<(WindowId, f64)> = None;
    for &cid in candidates {
        if cid == exclude {
            continue;
        }
        let Some(rect) = window_focus_rect(state, cid) else {
            continue;
        };
        let c = rect.center();
        if (c.x - from_center.x).abs() <= CO_CENTER_EPS
            && (c.y - from_center.y).abs() <= CO_CENTER_EPS
        {
            let dist = from_center.distance_to(c);
            if best.is_none_or(|(_, best_d)| dist < best_d) {
                best = Some((cid, dist));
            }
        }
    }
    best.map(|(wid, _)| wid)
}

fn find_neighbor_window(
    state: &WmState,
    wid: WindowId,
    dir: CardinalDirection,
    ignore_floating: bool,
) -> Option<WindowId> {
    let w = state.windows.get(&wid)?;
    if ignore_floating {
        return find_tiling_neighbor(state, wid, dir);
    }
    let ws = state.workspaces.get(&w.workspace)?;
    if ws.floating_windows.is_empty() {
        return find_tiling_neighbor(state, wid, dir);
    }

    let cur_rect = window_focus_rect(state, wid);
    match w.placement {
        WindowPlacement::Tiled(_) => {
            let tiling_neighbor = find_tiling_neighbor(state, wid, dir);
            let Some(cur_r) = cur_rect else {
                return tiling_neighbor;
            };
            let cur_c = cur_r.center();
            let best_float =
                find_spatial_candidate(state, cur_c, &ws.floating_windows, wid, dir);
            match (tiling_neighbor, best_float) {
                (Some(tn), Some((fw, f_primary))) => {
                    let tn_primary = window_focus_rect(state, tn)
                        .map(|r| directional_deltas(cur_c, r.center(), dir).0)
                        .unwrap_or(f64::INFINITY);
                    if f_primary < tn_primary - 1.0 {
                        Some(fw)
                    } else {
                        Some(tn)
                    }
                }
                (Some(tn), None) => Some(tn),
                (None, Some((fw, _))) => Some(fw),
                (None, None) => {
                    find_co_centered_candidate(state, cur_c, &ws.floating_windows, wid)
                }
            }
        }
        WindowPlacement::Floating => {
            let all_candidates = state.workspace_all_windows(&w.workspace);
            let Some(cur_r) = cur_rect else {
                return state.most_recent_window_in_container(ws.root_container);
            };
            let cur_c = cur_r.center();
            if let Some((target, _)) =
                find_spatial_candidate(state, cur_c, &all_candidates, wid, dir)
            {
                return Some(target);
            }
            // If no window's center lies strictly in `dir`, switch to the smallest enclosing
            // window that visibly extends past the floating window in `dir`.
            let enclosing = all_candidates
                .iter()
                .copied()
                .filter(|&cid| cid != wid)
                .filter_map(|cid| {
                    let r = window_focus_rect(state, cid)?;
                    if r.contains(cur_c) && rect_protrudes_in_direction(r, cur_r, dir) {
                        Some((cid, r.width * r.height))
                    } else {
                        None
                    }
                })
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(cid, _)| cid);
            if enclosing.is_some() {
                return enclosing;
            }
            find_co_centered_candidate(state, cur_c, &all_candidates, wid)
        }
        WindowPlacement::Minimized(_) => None,
    }
}

fn find_tiling_neighbor(
    state: &WmState,
    wid: WindowId,
    dir: CardinalDirection,
) -> Option<WindowId> {
    let WindowPlacement::Tiled(mut cid) = state.windows.get(&wid)?.placement else {
        return None;
    };
    let mut child = TilingChild::Window(wid);
    loop {
        let c = state.containers.get(&cid)?;
        if c.orientation == dir.orientation() {
            if let Some(idx) = c.child_index(child) {
                let next_idx = idx as isize + dir.focus_offset();
                if next_idx >= 0 && (next_idx as usize) < c.children.len() {
                    let neighbor = c.children[next_idx as usize];
                    return match neighbor {
                        TilingChild::Window(nwid) => Some(nwid),
                        TilingChild::Container(ncid) => {
                            find_leaf_snapped(state, ncid, dir.opposite())
                        }
                    };
                }
            }
        }
        match c.parent {
            ContainerParent::Container(pid) => {
                child = TilingChild::Container(cid);
                cid = pid;
            }
            ContainerParent::WorkspaceRoot(_) => return None,
        }
    }
}

fn find_workspace_snap_window(
    state: &WmState,
    ws_name: &str,
    snap_side: CardinalDirection,
    ignore_floating: bool,
) -> Option<WindowId> {
    let ws = state.workspaces.get(ws_name)?;
    let tiled_snap = find_leaf_snapped(state, ws.root_container, snap_side);
    if ignore_floating || ws.floating_windows.is_empty() {
        return tiled_snap;
    }
    let coord_for_side = |r: Rect| match snap_side {
        CardinalDirection::Left => -r.center().x,
        CardinalDirection::Right => r.center().x,
        CardinalDirection::Up => -r.center().y,
        CardinalDirection::Down => r.center().y,
    };
    let float_snap = ws
        .floating_windows
        .iter()
        .copied()
        .filter_map(|wid| window_focus_rect(state, wid).map(|r| (wid, coord_for_side(r))))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    match (tiled_snap, float_snap) {
        (Some(tw), Some((fw, f_val))) => {
            let t_val = window_focus_rect(state, tw)
                .map(coord_for_side)
                .unwrap_or(f64::NEG_INFINITY);
            if f_val > t_val {
                Some(fw)
            } else {
                Some(tw)
            }
        }
        (Some(tw), None) => Some(tw),
        (None, Some((fw, _))) => Some(fw),
        (None, None) => ws.floating_windows.last().copied(),
    }
}

fn find_leaf_snapped(
    state: &WmState,
    cid: ContainerId,
    snap_side: CardinalDirection,
) -> Option<WindowId> {
    let c = state.containers.get(&cid)?;
    if c.children.is_empty() {
        return None;
    }
    let chosen = if c.orientation == snap_side.orientation() {
        if snap_side.is_positive() {
            *c.children.last()?
        } else {
            *c.children.first()?
        }
    } else {
        c.effective_mru_child()?
    };
    match chosen {
        TilingChild::Window(wid) => Some(wid),
        TilingChild::Container(sub) => find_leaf_snapped(state, sub, snap_side),
    }
}

fn exec_move(
    state: &mut WmState,
    dir: CardinalDirection,
    flag_wid: Option<WindowId>,
    boundaries: MoveBoundaries,
    boundaries_action: MoveBoundariesAction,
    fail_if_fullscreen: bool,
    ctx: &ExecContext,
) -> CommandOutput {
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    if fail_if_fullscreen && state.windows[&wid].is_fullscreen {
        return CommandOutput::fail("Window is fullscreen");
    }
    let WindowPlacement::Tiled(parent_cid) = state.windows[&wid].placement else {
        return CommandOutput::fail("'move' only supports tiling windows");
    };

    let parent = state.containers[&parent_cid].clone();
    if parent.orientation == dir.orientation() {
        if let Some(idx) = parent.child_index(TilingChild::Window(wid)) {
            let target_idx = idx as isize + dir.focus_offset();
            if target_idx >= 0 && (target_idx as usize) < parent.children.len() {
                let neighbor = parent.children[target_idx as usize];
                match neighbor {
                    TilingChild::Window(nb_wid) => {
                        if parent.layout == Layout::Niri {
                            // Niri consume-window-into-column: stack `wid` with its neighbor in a
                            // cross-axis container inside the neighbor's column slot.
                            let col_frac = parent.niri_fractions.get(&neighbor).copied();
                            let col_cid = state.alloc_container(
                                ContainerParent::Container(parent_cid),
                                Layout::Tiles,
                                parent.orientation.opposite(),
                            );
                            let col = state.containers.get_mut(&col_cid).unwrap();
                            col.insert_child(TilingChild::Window(nb_wid), None, Some(1.0));
                            col.insert_child(TilingChild::Window(wid), None, Some(1.0));
                            col.mru_child = Some(TilingChild::Window(wid));

                            state.windows.get_mut(&nb_wid).unwrap().placement =
                                WindowPlacement::Tiled(col_cid);
                            state.windows.get_mut(&wid).unwrap().placement =
                                WindowPlacement::Tiled(col_cid);

                            let p_mut = state.containers.get_mut(&parent_cid).unwrap();
                            p_mut.remove_child(TilingChild::Window(wid));
                            let nb_pos = p_mut
                                .child_index(TilingChild::Window(nb_wid))
                                .unwrap_or(0);
                            p_mut.remove_child(TilingChild::Window(nb_wid));
                            p_mut.insert_child(
                                TilingChild::Container(col_cid),
                                Some(nb_pos),
                                Some(1.0),
                            );
                            if let Some(frac) = col_frac {
                                p_mut
                                    .niri_fractions
                                    .insert(TilingChild::Container(col_cid), frac);
                            }
                            return CommandOutput::ok();
                        }
                        let c_mut = state.containers.get_mut(&parent_cid).unwrap();
                        c_mut.children.swap(idx, target_idx as usize);
                        return CommandOutput::ok();
                    }
                    TilingChild::Container(ncid) => {
                        state
                            .containers
                            .get_mut(&parent_cid)
                            .unwrap()
                            .remove_child(TilingChild::Window(wid));
                        deep_move_in(state, wid, ncid, dir);
                        return CommandOutput::ok();
                    }
                }
            }
        }
    }

    // Walk up ancestors to find one whose parent matches dir.orientation() -> move_out.
    let mut cur_cid = parent_cid;
    while let ContainerParent::Container(grand_cid) = state.containers[&cur_cid].parent {
        if state.containers[&grand_cid].orientation == dir.orientation() {
            let cur_idx = state.containers[&grand_cid]
                .child_index(TilingChild::Container(cur_cid))
                .unwrap_or(0);
            state
                .containers
                .get_mut(&parent_cid)
                .unwrap()
                .remove_child(TilingChild::Window(wid));
            let insert_at = cur_idx + dir.insertion_offset();
            state.containers.get_mut(&grand_cid).unwrap().insert_child(
                TilingChild::Window(wid),
                Some(insert_at),
                None,
            );
            state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(grand_cid);
            return CommandOutput::ok();
        }
        cur_cid = grand_cid;
    }

    // Reached workspace root boundary.
    if boundaries == MoveBoundaries::AllMonitorsOuterFrame {
        let ws = state.windows[&wid].workspace.clone();
        let src_mon = state.workspaces[&ws].monitor_id;
        if let Some(dst_mon) =
            resolve_monitor_target(state, &MonitorTarget::Directional(dir), src_mon, false)
        {
            let dst_ws = state.monitor_slot(dst_mon).unwrap().visible_workspace.clone();
            let dst_root = state.workspaces[&dst_ws].root_container;
            let insert_idx = if dir.is_positive()
                && state.containers[&dst_root].orientation == dir.orientation()
            {
                Some(0)
            } else {
                None
            };
            move_window_to_workspace_internal(state, wid, &dst_ws, insert_idx);
            state.set_focus(dst_ws, Some(wid));
            return CommandOutput::ok();
        }
    }

    match boundaries_action {
        MoveBoundariesAction::Stop => CommandOutput::ok(),
        MoveBoundariesAction::Fail => CommandOutput::fail("Reached move boundary"),
        MoveBoundariesAction::CreateImplicitContainer => {
            let ws_name = state.windows[&wid].workspace.clone();
            let old_root_id = state.workspaces[&ws_name].root_container;
            // Never wrap a Niri strip root into a cross-axis Tiles root.
            if state.containers[&old_root_id].layout == Layout::Niri {
                return CommandOutput::ok();
            }
            // Only wrap if workspace has more than 1 window or root has different orientation.
            if state.workspace_tiled_windows_dfs(&ws_name).len() <= 1 {
                return CommandOutput::ok();
            }
            state
                .containers
                .get_mut(&parent_cid)
                .unwrap()
                .remove_child(TilingChild::Window(wid));
            let new_root_id = state.alloc_container(
                ContainerParent::WorkspaceRoot(ws_name.clone()),
                Layout::Tiles,
                dir.orientation(),
            );
            state.containers.get_mut(&old_root_id).unwrap().parent =
                ContainerParent::Container(new_root_id);
            state.workspaces.get_mut(&ws_name).unwrap().root_container = new_root_id;

            let new_root = state.containers.get_mut(&new_root_id).unwrap();
            new_root.insert_child(TilingChild::Container(old_root_id), Some(0), Some(1.0));
            new_root.insert_child(
                TilingChild::Window(wid),
                Some(dir.insertion_offset()),
                Some(1.0),
            );
            state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(new_root_id);
            CommandOutput::ok()
        }
    }
}

fn deep_move_in(state: &mut WmState, wid: WindowId, target_cid: ContainerId, dir: CardinalDirection) {
    let mut cur = target_cid;
    loop {
        let c = state.containers[&cur].clone();
        if c.orientation == dir.orientation() {
            let idx = if dir.is_positive() { 0 } else { c.children.len() };
            state.containers.get_mut(&cur).unwrap().insert_child(
                TilingChild::Window(wid),
                Some(idx),
                None,
            );
            state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(cur);
            return;
        }
        match c.effective_mru_child() {
            Some(TilingChild::Container(sub)) => cur = sub,
            Some(TilingChild::Window(mru_w)) => {
                let idx = c.child_index(TilingChild::Window(mru_w)).unwrap_or(0) + 1;
                state.containers.get_mut(&cur).unwrap().insert_child(
                    TilingChild::Window(wid),
                    Some(idx),
                    None,
                );
                state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(cur);
                return;
            }
            None => {
                state
                    .containers
                    .get_mut(&cur)
                    .unwrap()
                    .insert_child(TilingChild::Window(wid), None, None);
                state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(cur);
                return;
            }
        }
    }
}

fn exec_swap(
    state: &mut WmState,
    dir: FocusDirection,
    swap_focus: bool,
    wrap_around: bool,
    flag_wid: Option<WindowId>,
    ctx: &ExecContext,
) -> CommandOutput {
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let ws = state.windows[&wid].workspace.clone();
    let target_wid = match dir {
        FocusDirection::Cardinal(cdir) => find_tiling_neighbor(state, wid, cdir).or_else(|| {
            if wrap_around {
                let root = state.workspaces.get(&ws)?.root_container;
                find_leaf_snapped(state, root, cdir.opposite())
            } else {
                None
            }
        }),
        FocusDirection::DfsNext | FocusDirection::DfsPrev => {
            let leaves = state.workspace_tiled_windows_dfs(&ws);
            let idx = leaves.iter().position(|&id| id == wid);
            match (idx, dir) {
                (Some(i), FocusDirection::DfsNext) if i + 1 < leaves.len() => Some(leaves[i + 1]),
                (Some(_), FocusDirection::DfsNext) if wrap_around && !leaves.is_empty() => {
                    Some(leaves[0])
                }
                (Some(i), FocusDirection::DfsPrev) if i > 0 => Some(leaves[i - 1]),
                (Some(_), FocusDirection::DfsPrev) if wrap_around && !leaves.is_empty() => {
                    Some(*leaves.last().unwrap())
                }
                _ => None,
            }
        }
    };
    let Some(other_wid) = target_wid else {
        return CommandOutput::ok();
    };
    if other_wid == wid {
        return CommandOutput::ok();
    }
    let (WindowPlacement::Tiled(c1), WindowPlacement::Tiled(c2)) = (
        state.windows[&wid].placement,
        state.windows[&other_wid].placement,
    ) else {
        return CommandOutput::fail("'swap' only supports tiling windows");
    };

    if c1 == c2 {
        let container = state.containers.get_mut(&c1).unwrap();
        let i1 = container.child_index(TilingChild::Window(wid)).unwrap();
        let i2 = container.child_index(TilingChild::Window(other_wid)).unwrap();
        container.children.swap(i1, i2);
        let w1 = container.weights.get(&TilingChild::Window(wid)).copied().unwrap_or(1.0);
        let w2 = container.weights.get(&TilingChild::Window(other_wid)).copied().unwrap_or(1.0);
        container.weights.insert(TilingChild::Window(wid), w2);
        container.weights.insert(TilingChild::Window(other_wid), w1);
    } else {
        let (i1, w1) = state.containers.get_mut(&c1).unwrap().remove_child(TilingChild::Window(wid)).unwrap();
        let (i2, w2) = state.containers.get_mut(&c2).unwrap().remove_child(TilingChild::Window(other_wid)).unwrap();
        state.containers.get_mut(&c1).unwrap().insert_child(TilingChild::Window(other_wid), Some(i1), Some(w1));
        state.containers.get_mut(&c2).unwrap().insert_child(TilingChild::Window(wid), Some(i2), Some(w2));
        state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(c2);
        state.windows.get_mut(&other_wid).unwrap().placement = WindowPlacement::Tiled(c1);
    }
    if swap_focus {
        state.set_focus(ws, Some(other_wid));
    }
    CommandOutput::ok()
}

fn exec_join_with(
    state: &mut WmState,
    dir: CardinalDirection,
    flag_wid: Option<WindowId>,
    ctx: &ExecContext,
) -> CommandOutput {
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let WindowPlacement::Tiled(orig_parent_cid) = state.windows[&wid].placement else {
        return CommandOutput::fail("'join-with' only supports tiling windows");
    };

    // Find closest ancestor with neighbor in `dir`.
    let mut cid = orig_parent_cid;
    let mut child = TilingChild::Window(wid);
    let found = loop {
        let c = state.containers[&cid].clone();
        if c.orientation == dir.orientation() {
            if let Some(idx) = c.child_index(child) {
                let nidx = idx as isize + dir.focus_offset();
                if nidx >= 0 && (nidx as usize) < c.children.len() {
                    break Some((cid, c.children[nidx as usize]));
                }
            }
        }
        match c.parent {
            ContainerParent::Container(pid) => {
                child = TilingChild::Container(cid);
                cid = pid;
            }
            ContainerParent::WorkspaceRoot(_) => break None,
        }
    };

    let Some((common_cid, neighbor)) = found else {
        return CommandOutput::fail("No neighbor window in that direction");
    };

    state
        .containers
        .get_mut(&orig_parent_cid)
        .unwrap()
        .remove_child(TilingChild::Window(wid));

    match neighbor {
        TilingChild::Container(ncid) => {
            deep_move_in(state, wid, ncid, dir);
        }
        TilingChild::Window(nwid) => {
            let parent_ori = state.containers[&common_cid].orientation;
            let (n_idx, n_weight) = state
                .containers
                .get_mut(&common_cid)
                .unwrap()
                .remove_child(TilingChild::Window(nwid))
                .unwrap();
            let new_cid = state.alloc_container(
                ContainerParent::Container(common_cid),
                Layout::Tiles,
                parent_ori.opposite(),
            );
            state.containers.get_mut(&common_cid).unwrap().insert_child(
                TilingChild::Container(new_cid),
                Some(n_idx),
                Some(n_weight),
            );
            let new_c = state.containers.get_mut(&new_cid).unwrap();
            if dir.is_positive() {
                new_c.insert_child(TilingChild::Window(wid), Some(0), Some(1.0));
                new_c.insert_child(TilingChild::Window(nwid), Some(1), Some(1.0));
            } else {
                new_c.insert_child(TilingChild::Window(nwid), Some(0), Some(1.0));
                new_c.insert_child(TilingChild::Window(wid), Some(1), Some(1.0));
            }
            state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(new_cid);
            state.windows.get_mut(&nwid).unwrap().placement = WindowPlacement::Tiled(new_cid);
        }
    }
    CommandOutput::ok()
}

fn exec_split(
    state: &mut WmState,
    split: SplitArg,
    flag_wid: Option<WindowId>,
    ctx: &ExecContext,
) -> CommandOutput {
    if state.config.enable_normalization_flatten_containers {
        return CommandOutput::fail(
            "'split' command has no effect when 'enable-normalization-flatten-containers = true'",
        );
    }
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let WindowPlacement::Tiled(parent_cid) = state.windows[&wid].placement else {
        return CommandOutput::fail("'split' only supports tiling windows");
    };
    let parent_ori = state.containers[&parent_cid].orientation;
    let target_ori = match split {
        SplitArg::Horizontal => Orientation::Horizontal,
        SplitArg::Vertical => Orientation::Vertical,
        SplitArg::Opposite => parent_ori.opposite(),
    };
    if state.containers[&parent_cid].children.len() == 1 {
        state.containers.get_mut(&parent_cid).unwrap().orientation = target_ori;
        return CommandOutput::ok();
    }
    let (idx, weight) = state
        .containers
        .get_mut(&parent_cid)
        .unwrap()
        .remove_child(TilingChild::Window(wid))
        .unwrap();
    let new_cid = state.alloc_container(
        ContainerParent::Container(parent_cid),
        Layout::Tiles,
        target_ori,
    );
    state.containers.get_mut(&new_cid).unwrap().insert_child(
        TilingChild::Window(wid),
        Some(0),
        Some(1.0),
    );
    state.containers.get_mut(&parent_cid).unwrap().insert_child(
        TilingChild::Container(new_cid),
        Some(idx),
        Some(weight),
    );
    state.windows.get_mut(&wid).unwrap().placement = WindowPlacement::Tiled(new_cid);
    CommandOutput::ok()
}

fn exec_resize(
    state: &mut WmState,
    dim: ResizeDimension,
    units: ResizeUnits,
    flag_wid: Option<WindowId>,
    ctx: &ExecContext,
) -> CommandOutput {
    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let WindowPlacement::Tiled(parent_cid) = state.windows[&wid].placement else {
        return CommandOutput::fail("'resize' doesn't support floating windows");
    };
    let target_ori = match dim {
        ResizeDimension::Width => Orientation::Horizontal,
        ResizeDimension::Height => Orientation::Vertical,
        ResizeDimension::Smart => state.containers[&parent_cid].orientation,
        ResizeDimension::SmartOpposite => state.containers[&parent_cid].orientation.opposite(),
    };

    let mut cid = parent_cid;
    let mut child = TilingChild::Window(wid);
    loop {
        let c = state.containers[&cid].clone();
        if c.layout == Layout::Niri && c.orientation == target_ori {
            let ws_name = state.windows[&wid].workspace.clone();
            let viewport = state
                .workspaces
                .get(&ws_name)
                .and_then(|ws| state.monitor_slot(ws.monitor_id))
                .map(|m| match target_ori {
                    Orientation::Horizontal => m.info.visible_rect.width,
                    Orientation::Vertical => m.info.visible_rect.height,
                })
                .unwrap_or(1920.0)
                .max(1.0);
            let cur_frac = c
                .niri_fractions
                .get(&child)
                .copied()
                .unwrap_or_else(|| state.config.niri.default_column_fraction())
                .clamp(0.15, 1.0);
            let new_frac = match units {
                ResizeUnits::Add(u) => (cur_frac + (u as f64) / viewport).clamp(0.15, 1.0),
                ResizeUnits::Subtract(u) => (cur_frac - (u as f64) / viewport).clamp(0.15, 1.0),
                ResizeUnits::Set(u) => ((u as f64) / viewport).clamp(0.15, 1.0),
                ResizeUnits::CyclePreset => {
                    let presets = state.config.niri.preset_fractions();
                    presets
                        .iter()
                        .copied()
                        .find(|&p| p > cur_frac + 0.01)
                        .unwrap_or_else(|| presets[0])
                }
            };
            let c_mut = state.containers.get_mut(&cid).unwrap();
            c_mut.niri_fractions.insert(child, new_frac);
            return CommandOutput::ok();
        }
        if c.layout == Layout::Tiles && c.orientation == target_ori && c.children.len() > 1 {
            let cur_w = c.weights.get(&child).copied().unwrap_or(100.0);
            let diff = match units {
                ResizeUnits::Set(u) => u as f64 - cur_w,
                ResizeUnits::Add(u) => u as f64,
                ResizeUnits::Subtract(u) => -(u as f64),
                ResizeUnits::CyclePreset => {
                    return CommandOutput::fail(
                        "'resize ... cycle' is only supported inside a 'niri' layout container",
                    );
                }
            };
            let sibling_count = (c.children.len() - 1) as f64;
            let c_mut = state.containers.get_mut(&cid).unwrap();
            c_mut.weights.insert(child, (cur_w + diff).max(1.0));
            for &sib in &c.children {
                if sib != child {
                    let sw = c_mut.weights.get(&sib).copied().unwrap_or(100.0);
                    c_mut
                        .weights
                        .insert(sib, (sw - diff / sibling_count).max(1.0));
                }
            }
            return CommandOutput::ok();
        }
        match c.parent {
            ContainerParent::Container(pid) => {
                child = TilingChild::Container(cid);
                cid = pid;
            }
            ContainerParent::WorkspaceRoot(_) => {
                return CommandOutput::fail("Can't resize: no suitable tiles parent container");
            }
        }
    }
}

fn balance_container(state: &mut WmState, cid: ContainerId) {
    let Some(c) = state.containers.get(&cid).cloned() else {
        return;
    };
    if c.layout == Layout::Tiles && !c.children.is_empty() {
        let avg = c.avg_weight();
        if let Some(c_mut) = state.containers.get_mut(&cid) {
            for &ch in &c.children {
                c_mut.weights.insert(ch, avg);
            }
        }
    } else if c.layout == Layout::Niri && !c.children.is_empty() {
        let default_frac = state.config.niri.default_column_fraction();
        if let Some(c_mut) = state.containers.get_mut(&cid) {
            for &ch in &c.children {
                c_mut.niri_fractions.insert(ch, default_frac);
            }
        }
    }
    for ch in c.children {
        if let TilingChild::Container(sub) = ch {
            balance_container(state, sub);
        }
    }
}

fn flatten_workspace_into_root(state: &mut WmState, ws_name: &str) {
    let Some(ws) = state.workspaces.get(ws_name).cloned() else {
        return;
    };
    let leaves = state.workspace_tiled_windows_dfs(ws_name);
    let root_id = ws.root_container;
    let nested: Vec<ContainerId> = state
        .containers
        .keys()
        .copied()
        .filter(|&cid| cid != root_id && is_descendant_of(state, cid, root_id))
        .collect();
    for cid in nested {
        state.containers.shift_remove(&cid);
    }
    let focused_wid = state.focus.window_id;
    if let Some(root) = state.containers.get_mut(&root_id) {
        root.children.clear();
        root.weights.clear();
        for wid in &leaves {
            root.insert_child(TilingChild::Window(*wid), None, Some(1.0));
        }
        if let Some(fw) = focused_wid {
            if leaves.contains(&fw) {
                root.mru_child = Some(TilingChild::Window(fw));
            }
        }
    }
    for wid in leaves {
        if let Some(w) = state.windows.get_mut(&wid) {
            w.placement = WindowPlacement::Tiled(root_id);
        }
    }
}

fn is_descendant_of(state: &WmState, mut cid: ContainerId, ancestor: ContainerId) -> bool {
    while let Some(c) = state.containers.get(&cid) {
        match c.parent {
            ContainerParent::Container(pid) if pid == ancestor => return true,
            ContainerParent::Container(pid) => cid = pid,
            ContainerParent::WorkspaceRoot(_) => return false,
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn exec_layout(
    state: &mut WmState,
    layouts: &[LayoutArg],
    flag_wid: Option<WindowId>,
    flag_ws: Option<&str>,
    root: bool,
    fail_if_noop: bool,
    for_next_detected_window: bool,
    ctx: &ExecContext,
) -> CommandOutput {
    if for_next_detected_window {
        state.next_detected_window_floating = Some(layouts[0] == LayoutArg::Floating);
        return CommandOutput::ok();
    }

    if root {
        let ws_name = resolve_target_workspace(state, flag_ws, ctx);
        state.ensure_workspace(&ws_name, None);
        let root_cid = state.workspaces[&ws_name].root_container;
        return apply_layout_to_container(state, root_cid, layouts, fail_if_noop);
    }

    let wid = match resolve_target_window(state, flag_wid, ctx) {
        Ok(id) => id,
        Err(e) => return e,
    };

    let ws_name = state.windows[&wid].workspace.clone();
    let root_cid = state.workspaces[&ws_name].root_container;
    let is_tiling_or_floating_only = layouts
        .iter()
        .all(|l| matches!(l, LayoutArg::Tiling | LayoutArg::Floating));
    let targets_niri = layouts
        .iter()
        .any(|l| matches!(l, LayoutArg::Niri | LayoutArg::HNiri | LayoutArg::VNiri));
    let root_is_niri = state
        .containers
        .get(&root_cid)
        .is_some_and(|c| c.layout == Layout::Niri);

    // Niri is a workspace-root scrolling mode: entering Niri or switching out of a Niri
    // workspace (e.g. `layout tiles ...` or `layout accordion ...`) always operates on the
    // workspace root container so stacked sub-columns never trap the user inside Niri.
    if !is_tiling_or_floating_only && (targets_niri || root_is_niri) {
        let out = apply_layout_to_container(state, root_cid, layouts, fail_if_noop);
        let now_left_niri = root_is_niri
            && state
                .containers
                .get(&root_cid)
                .is_some_and(|c| c.layout != Layout::Niri);
        if now_left_niri {
            // Unwrap Niri vertical column stacks so every window in the workspace cleanly adopts
            // the target tiles/accordion layout without leftover nested sub-containers.
            flatten_workspace_into_root(state, &ws_name);
        }
        return out;
    }

    let target = layouts.iter().copied().find(|&arg| !window_matches_layout(state, wid, arg));
    let Some(chosen) = target else {
        return if fail_if_noop {
            CommandOutput::fail("Layout unchanged")
        } else {
            CommandOutput::ok()
        };
    };

    match chosen {
        LayoutArg::Floating => {
            let w = state.windows[&wid].clone();
            if let WindowPlacement::Tiled(cid) = w.placement {
                if let Some(c) = state.containers.get_mut(&cid) {
                    c.remove_child(TilingChild::Window(wid));
                }
                state
                    .workspaces
                    .get_mut(&w.workspace)
                    .unwrap()
                    .floating_windows
                    .push(wid);
                let w_mut = state.windows.get_mut(&wid).unwrap();
                if let Some(cur_phys) = w_mut.last_applied_physical_rect {
                    w_mut.floating_rect = Some(cur_phys);
                }
                w_mut.placement = WindowPlacement::Floating;
            }
            CommandOutput::ok()
        }
        LayoutArg::Tiling => {
            let w = state.windows[&wid].clone();
            if w.placement == WindowPlacement::Floating {
                let ws = state.workspaces.get_mut(&w.workspace).unwrap();
                ws.floating_windows.retain(|&id| id != wid);
                let root_cid = ws.root_container;
                state.containers.get_mut(&root_cid).unwrap().insert_child(
                    TilingChild::Window(wid),
                    None,
                    None,
                );
                if let Some(w_mut) = state.windows.get_mut(&wid) {
                    w_mut.placement = WindowPlacement::Tiled(root_cid);
                    w_mut.last_applied_physical_rect = None;
                    w_mut.last_applied_virtual_rect = None;
                    w_mut.is_hidden = false;
                }
                state.mark_window_mru(wid);
            }
            CommandOutput::ok()
        }
        other => {
            let WindowPlacement::Tiled(cid) = state.windows[&wid].placement else {
                return CommandOutput::fail("Can't change container layout of a floating window");
            };
            apply_layout_to_container(state, cid, &[other], fail_if_noop)
        }
    }
}

fn window_matches_layout(state: &WmState, wid: WindowId, arg: LayoutArg) -> bool {
    let Some(w) = state.windows.get(&wid) else {
        return false;
    };
    match (w.placement, arg) {
        (WindowPlacement::Floating, LayoutArg::Floating) => true,
        (WindowPlacement::Tiled(_), LayoutArg::Tiling) => true,
        (WindowPlacement::Tiled(cid), other) => {
            container_matches_layout(state, cid, other)
        }
        _ => false,
    }
}

fn container_matches_layout(state: &WmState, cid: ContainerId, arg: LayoutArg) -> bool {
    let Some(c) = state.containers.get(&cid) else {
        return false;
    };
    match arg {
        LayoutArg::Tiles => c.layout == Layout::Tiles,
        LayoutArg::Accordion => c.layout == Layout::Accordion,
        LayoutArg::Niri => c.layout == Layout::Niri,
        LayoutArg::Horizontal => c.orientation == Orientation::Horizontal,
        LayoutArg::Vertical => c.orientation == Orientation::Vertical,
        LayoutArg::HTiles => c.layout == Layout::Tiles && c.orientation == Orientation::Horizontal,
        LayoutArg::VTiles => c.layout == Layout::Tiles && c.orientation == Orientation::Vertical,
        LayoutArg::HAccordion => {
            c.layout == Layout::Accordion && c.orientation == Orientation::Horizontal
        }
        LayoutArg::VAccordion => {
            c.layout == Layout::Accordion && c.orientation == Orientation::Vertical
        }
        LayoutArg::HNiri => c.layout == Layout::Niri && c.orientation == Orientation::Horizontal,
        LayoutArg::VNiri => c.layout == Layout::Niri && c.orientation == Orientation::Vertical,
        LayoutArg::Tiling | LayoutArg::Floating => false,
    }
}

fn apply_layout_to_container(
    state: &mut WmState,
    cid: ContainerId,
    layouts: &[LayoutArg],
    fail_if_noop: bool,
) -> CommandOutput {
    let chosen = layouts
        .iter()
        .copied()
        .find(|&arg| !container_matches_layout(state, cid, arg));
    let Some(arg) = chosen else {
        return if fail_if_noop {
            CommandOutput::fail("Container layout unchanged")
        } else {
            CommandOutput::ok()
        };
    };
    let Some(c) = state.containers.get_mut(&cid) else {
        return CommandOutput::fail("Container not found");
    };
    let old_ori = c.orientation;
    let old_layout = c.layout;
    match arg {
        LayoutArg::Tiles => c.layout = Layout::Tiles,
        LayoutArg::Accordion => c.layout = Layout::Accordion,
        LayoutArg::Niri => c.layout = Layout::Niri,
        LayoutArg::Horizontal => c.orientation = Orientation::Horizontal,
        LayoutArg::Vertical => c.orientation = Orientation::Vertical,
        LayoutArg::HTiles => {
            c.layout = Layout::Tiles;
            c.orientation = Orientation::Horizontal;
        }
        LayoutArg::VTiles => {
            c.layout = Layout::Tiles;
            c.orientation = Orientation::Vertical;
        }
        LayoutArg::HAccordion => {
            c.layout = Layout::Accordion;
            c.orientation = Orientation::Horizontal;
        }
        LayoutArg::VAccordion => {
            c.layout = Layout::Accordion;
            c.orientation = Orientation::Vertical;
        }
        LayoutArg::HNiri => {
            c.layout = Layout::Niri;
            c.orientation = Orientation::Horizontal;
        }
        LayoutArg::VNiri => {
            c.layout = Layout::Niri;
            c.orientation = Orientation::Vertical;
        }
        LayoutArg::Tiling | LayoutArg::Floating => {}
    }
    let new_ori = c.orientation;
    if c.layout == Layout::Niri && (old_layout != Layout::Niri || new_ori != old_ori) {
        c.niri_scroll_initialized = false;
        c.scroll_offset = 0.0;
    }
    if state.config.enable_normalization_opposite_orientation_for_nested_containers
        && new_ori != old_ori
    {
        // Flip ancestors so opposite-orientation normalization preserves this container's new orientation.
        let mut cur = cid;
        while let ContainerParent::Container(pid) = state.containers[&cur].parent {
            if let Some(p) = state.containers.get_mut(&pid) {
                p.orientation = p.orientation.opposite();
            }
            cur = pid;
        }
    }
    CommandOutput::ok()
}

fn resolve_monitor_target(
    state: &WmState,
    target: &MonitorTarget,
    from_mon_id: usize,
    wrap_around: bool,
) -> Option<usize> {
    let infos = state.monitor_infos();
    if infos.is_empty() {
        return None;
    }
    match target {
        MonitorTarget::Patterns(descs) => {
            for d in descs {
                if let Some(m) = MonitorInfo::resolve_description(d, &infos) {
                    return Some(m.id);
                }
            }
            None
        }
        MonitorTarget::Relative(np) => {
            let pos = infos.iter().position(|m| m.id == from_mon_id).unwrap_or(0);
            let next = match np {
                NextPrev::Next if pos + 1 < infos.len() => Some(pos + 1),
                NextPrev::Next if wrap_around => Some(0),
                NextPrev::Prev if pos > 0 => Some(pos - 1),
                NextPrev::Prev if wrap_around => Some(infos.len() - 1),
                _ => None,
            }?;
            Some(infos[next].id)
        }
        MonitorTarget::Directional(dir) => {
            let cur = infos.iter().find(|m| m.id == from_mon_id)?;
            let mut candidates: Vec<&MonitorInfo> = infos
                .iter()
                .filter(|m| {
                    if m.id == cur.id {
                        return false;
                    }
                    let y_overlap =
                        m.rect.min_y() < cur.rect.max_y() && cur.rect.min_y() < m.rect.max_y();
                    match dir {
                        CardinalDirection::Left => y_overlap && m.rect.center().x < cur.rect.center().x,
                        CardinalDirection::Right => y_overlap && m.rect.center().x > cur.rect.center().x,
                        CardinalDirection::Up => !y_overlap && m.rect.center().y < cur.rect.center().y,
                        CardinalDirection::Down => !y_overlap && m.rect.center().y > cur.rect.center().y,
                    }
                })
                .collect();
            candidates.sort_by(|a, b| {
                a.rect
                    .center()
                    .distance_to(cur.rect.center())
                    .partial_cmp(&b.rect.center().distance_to(cur.rect.center()))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            if let Some(best) = candidates.first() {
                return Some(best.id);
            }
            if wrap_around && infos.len() > 1 {
                // Wrap to farthest monitor in opposite direction.
                let opp = dir.opposite();
                let mut far: Vec<&MonitorInfo> = infos
                    .iter()
                    .filter(|m| m.id != cur.id)
                    .filter(|m| match opp {
                        CardinalDirection::Left => m.rect.center().x < cur.rect.center().x,
                        CardinalDirection::Right => m.rect.center().x > cur.rect.center().x,
                        CardinalDirection::Up => m.rect.center().y < cur.rect.center().y,
                        CardinalDirection::Down => m.rect.center().y > cur.rect.center().y,
                    })
                    .collect();
                far.sort_by(|a, b| {
                    b.rect
                        .center()
                        .distance_to(cur.rect.center())
                        .partial_cmp(&a.rect.center().distance_to(cur.rect.center()))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                return far.first().map(|m| m.id);
            }
            None
        }
    }
}

fn resolve_monitor_id_filters(state: &WmState, filters: &[MonitorIdFilter]) -> Vec<usize> {
    let mut out = Vec::new();
    for f in filters {
        match f {
            MonitorIdFilter::All => return state.monitors.iter().map(|m| m.info.id).collect(),
            MonitorIdFilter::Focused => out.push(state.focus.monitor_id),
            MonitorIdFilter::Mouse => {
                if let Some(m) = state
                    .monitors
                    .iter()
                    .find(|m| m.info.rect.contains(state.mouse_position))
                {
                    out.push(m.info.id);
                }
            }
            MonitorIdFilter::Index(idx) => {
                if let Some(m) = state.monitors.get(*idx) {
                    out.push(m.info.id);
                }
            }
        }
    }
    out
}

fn eval_monitor_var(m: &MonitorInfo, var: &FormatVar) -> String {
    match var {
        FormatVar::MonitorId | FormatVar::MonitorAppkitNsscreenScreensId => m.id.to_string(),
        FormatVar::MonitorName => m.name.clone(),
        FormatVar::MonitorIsMain => m.is_main.to_string(),
        FormatVar::Newline => "\n".to_string(),
        FormatVar::Tab => "\t".to_string(),
        _ => String::new(),
    }
}

fn eval_workspace_var(state: &WmState, ws_name: &str, var: &FormatVar) -> String {
    let mon = state
        .workspaces
        .get(ws_name)
        .and_then(|ws| state.monitor_slot(ws.monitor_id))
        .map(|m| &m.info);
    match var {
        FormatVar::Workspace => ws_name.to_string(),
        FormatVar::WorkspaceIsFocused => (state.focus.workspace == ws_name).to_string(),
        FormatVar::WorkspaceIsVisible => state.is_workspace_visible(ws_name).to_string(),
        FormatVar::WorkspaceRootContainerLayout => state
            .workspaces
            .get(ws_name)
            .and_then(|ws| state.containers.get(&ws.root_container))
            .map(|c| format_container_layout(c.layout, c.orientation))
            .unwrap_or_default(),
        FormatVar::MonitorId
        | FormatVar::MonitorAppkitNsscreenScreensId
        | FormatVar::MonitorName
        | FormatVar::MonitorIsMain => mon.map(|m| eval_monitor_var(m, var)).unwrap_or_default(),
        FormatVar::Newline => "\n".to_string(),
        FormatVar::Tab => "\t".to_string(),
        _ => String::new(),
    }
}

fn eval_format_var_for_window(
    state: &WmState,
    wid: Option<WindowId>,
    var: &FormatVar,
) -> String {
    let w = wid.and_then(|id| state.windows.get(&id));
    let ws_name = w
        .map(|w| w.workspace.as_str())
        .unwrap_or(state.focus.workspace.as_str());
    match var {
        FormatVar::WindowId | FormatVar::WindowIdNative => {
            w.map(|w| w.id.0.to_string()).unwrap_or_default()
        }
        FormatVar::WindowIsFullscreen => {
            w.map(|w| w.is_fullscreen.to_string()).unwrap_or_default()
        }
        FormatVar::WindowTitle => w.map(|w| w.title.clone()).unwrap_or_default(),
        FormatVar::WindowLayout | FormatVar::WindowParentContainerLayout => w
            .map(|w| match w.placement {
                WindowPlacement::Floating => "floating".to_string(),
                WindowPlacement::Minimized(_) => "minimized".to_string(),
                WindowPlacement::Tiled(cid) => state
                    .containers
                    .get(&cid)
                    .map(|c| format_container_layout(c.layout, c.orientation))
                    .unwrap_or_default(),
            })
            .unwrap_or_default(),
        FormatVar::AppBundleId => w.map(|w| w.app_bundle_id.clone()).unwrap_or_default(),
        FormatVar::AppName => w.map(|w| w.app_name.clone()).unwrap_or_default(),
        FormatVar::AppPid => w.map(|w| w.app_pid.to_string()).unwrap_or_default(),
        FormatVar::AppExecPath | FormatVar::AppBundlePath => {
            w.map(|w| w.app_exec_path.clone()).unwrap_or_default()
        }
        _ => eval_workspace_var(state, ws_name, var),
    }
}

fn format_container_layout(layout: Layout, ori: Orientation) -> String {
    match (layout, ori) {
        (Layout::Tiles, Orientation::Horizontal) => "h_tiles".to_string(),
        (Layout::Tiles, Orientation::Vertical) => "v_tiles".to_string(),
        (Layout::Accordion, Orientation::Horizontal) => "h_accordion".to_string(),
        (Layout::Accordion, Orientation::Vertical) => "v_accordion".to_string(),
        (Layout::Niri, Orientation::Horizontal) => "h_niri".to_string(),
        (Layout::Niri, Orientation::Vertical) => "v_niri".to_string(),
    }
}

fn format_entities<T>(
    format_str: &str,
    json: bool,
    items: &[T],
    eval: impl Fn(&T, &FormatVar) -> String,
) -> CommandOutput {
    let parts = match parse_percent_interpolation(format_str) {
        Ok(p) => p,
        Err(e) => return CommandOutput::fail(e),
    };

    if json {
        let mut arr = Vec::with_capacity(items.len());
        for item in items {
            let mut obj = serde_json::Map::new();
            for part in &parts {
                if let StringOrVar::Var(name) = part {
                    if let Some(var) = FormatVar::parse(name) {
                        let raw = eval(item, &var);
                        let val = match var {
                            FormatVar::WindowId
                            | FormatVar::WindowIdNative
                            | FormatVar::MonitorId
                            | FormatVar::MonitorAppkitNsscreenScreensId
                            | FormatVar::AppPid => raw
                                .parse::<i64>()
                                .map(serde_json::Value::from)
                                .unwrap_or_else(|_| serde_json::Value::String(raw)),
                            FormatVar::WindowIsFullscreen
                            | FormatVar::WorkspaceIsFocused
                            | FormatVar::WorkspaceIsVisible
                            | FormatVar::MonitorIsMain => raw
                                .parse::<bool>()
                                .map(serde_json::Value::from)
                                .unwrap_or_else(|_| serde_json::Value::String(raw)),
                            _ => serde_json::Value::String(raw),
                        };
                        obj.insert(var.as_str().to_string(), val);
                    }
                }
            }
            arr.push(serde_json::Value::Object(obj));
        }
        return CommandOutput::ok_line(serde_json::to_string(&arr).unwrap());
    }

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(items.len());
    for item in items {
        let mut cols = vec![String::new()];
        for part in &parts {
            match part {
                StringOrVar::Literal(lit) => cols.last_mut().unwrap().push_str(lit),
                StringOrVar::Var(name) => {
                    if let Some(var) = FormatVar::parse(name) {
                        if var == FormatVar::RightPadding {
                            cols.push(String::new());
                        } else {
                            cols.last_mut().unwrap().push_str(&eval(item, &var));
                        }
                    }
                }
            }
        }
        rows.push(cols);
    }

    let lines = align_rows_with_right_padding(&rows);
    CommandOutput {
        exit_code: EXIT_OK,
        stdout: lines,
        stderr: Vec::new(),
    }
}

#[allow(dead_code)]
fn _rect_unused(_: Rect, _: Point) {}
