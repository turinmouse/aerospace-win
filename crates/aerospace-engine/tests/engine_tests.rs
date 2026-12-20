use aerospace_core::config::parse_config;
use aerospace_core::model::{MonitorInfo, Rect, WindowId};
use aerospace_core::shell::parse_shell_expr;
use aerospace_engine::commands::{execute_shell, trigger_hotkey, ExecContext};
use aerospace_engine::layout::apply_layout;
use aerospace_engine::tree::{PlatformEffect, WindowPlacement, WindowSnapshot, WmState};

fn two_monitors() -> Vec<MonitorInfo> {
    vec![
        MonitorInfo {
            id: 1,
            name: "Primary Dell".into(),
            rect: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            visible_rect: Rect::new(0.0, 0.0, 1920.0, 1040.0),
            is_main: true,
        },
        MonitorInfo {
            id: 2,
            name: "Secondary LG".into(),
            rect: Rect::new(1920.0, 0.0, 1920.0, 1080.0),
            visible_rect: Rect::new(1920.0, 0.0, 1920.0, 1040.0),
            is_main: false,
        },
    ]
}

fn snap(id: u64, app: &str, title: &str) -> WindowSnapshot {
    WindowSnapshot {
        id: WindowId(id),
        title: title.into(),
        app_bundle_id: app.into(),
        app_name: app.into(),
        app_pid: (1000 + id) as i32,
        app_exec_path: format!("C:\\Program Files\\{app}\\{app}.exe"),
        rect: Rect::new(100.0, 100.0, 800.0, 600.0),
        is_minimized: false,
        is_floating_heuristic: false,
    }
}

fn run(state: &mut WmState, cmd: &str) -> aerospace_engine::commands::CommandOutput {
    let expr = parse_shell_expr(cmd, true, false).expect("parse cmd");
    let out = execute_shell(state, &expr, &ExecContext::default());
    apply_layout(state);
    out
}

#[test]
fn tiles_layout_and_gaps_math() {
    let parsed = parse_config(
        r#"
        config-version = 2
        gaps.outer.left = 10
        gaps.outer.right = 10
        gaps.outer.top = 20
        gaps.outer.bottom = 20
        gaps.inner.horizontal = 10
        persistent-workspaces = ['1', '2']
        "#,
    );
    assert!(parsed.errors.is_empty());
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "wt", "Terminal"), false);
    state.add_window(snap(2, "code", "Editor"), false);
    state.drain_effects();

    apply_layout(&mut state);
    // Padded rect: x=10, y=20, w=1900, h=1000.
    // Two windows horizontally with inner.horizontal=10:
    // Each gets weight=950; child 0: x=10, w=945; child 1: x=965, w=945 (gap = 10px).
    let r1 = state.windows[&WindowId(1)].last_applied_physical_rect.unwrap();
    let r2 = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert!((r1.x - 10.0).abs() < 0.01);
    assert!((r1.width - 945.0).abs() < 0.01);
    assert!((r2.x - 965.0).abs() < 0.01);
    assert!((r2.width - 945.0).abs() < 0.01);
    assert!((r2.x - (r1.x + r1.width) - 10.0).abs() < 0.01);
}

#[test]
fn accordion_layout_padding_matches_upstream() {
    let parsed = parse_config(
        r#"
        config-version = 2
        accordion-padding = 30
        default-root-container-layout = 'accordion'
        persistent-workspaces = ['1']
        "#,
    );
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "a", "A"), false);
    state.add_window(snap(2, "b", "B"), false);
    state.add_window(snap(3, "c", "C"), false);
    state.set_focus("1".into(), Some(WindowId(2)));
    apply_layout(&mut state);

    // n=3, mru=1 (window 2):
    // idx=0 -> (0, 30)  => x=0,  w=1890
    // idx=1 -> (30, 30) => x=30, w=1860
    // idx=2 -> (30, 0)  => x=30, w=1890
    let r1 = state.windows[&WindowId(1)].last_applied_physical_rect.unwrap();
    let r2 = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    let r3 = state.windows[&WindowId(3)].last_applied_physical_rect.unwrap();
    assert!((r1.x - 0.0).abs() < 0.01 && (r1.width - 1890.0).abs() < 0.01);
    assert!((r2.x - 30.0).abs() < 0.01 && (r2.width - 1860.0).abs() < 0.01);
    assert!((r3.x - 30.0).abs() < 0.01 && (r3.width - 1890.0).abs() < 0.01);
}

#[test]
fn focus_move_join_resize_flatten_and_workspace_switching() {
    let parsed = parse_config(aerospace_core::config::DEFAULT_CONFIG_TOML);
    let mut state = WmState::new(parsed.config, None, two_monitors());
    state.add_window(snap(1, "wt", "Term 1"), false);
    state.add_window(snap(2, "code", "Code"), false);
    state.add_window(snap(3, "chrome", "Browser"), false);
    state.set_focus("1".into(), Some(WindowId(1)));
    apply_layout(&mut state);

    // Focus right -> window 2.
    run(&mut state, "focus right");
    assert_eq!(state.focus.window_id, Some(WindowId(2)));

    // Move right swaps window 2 with window 3.
    run(&mut state, "move right");
    assert_eq!(
        state.workspace_tiled_windows_dfs("1"),
        vec![WindowId(1), WindowId(3), WindowId(2)]
    );

    // Join with left nests window 2 with window 3 in a vertical container.
    run(&mut state, "join-with left");
    let ws1_root = state.workspaces["1"].root_container;
    assert_eq!(state.containers[&ws1_root].children.len(), 2);

    // Resize width +100 changes weights.
    let res = run(&mut state, "resize width +100");
    assert_eq!(res.exit_code, 0);

    // Flatten workspace tree brings all 3 windows back under root.
    run(&mut state, "flatten-workspace-tree");
    assert_eq!(state.containers[&ws1_root].children.len(), 3);

    // Move window 2 to workspace 5 and switch back-and-forth.
    run(&mut state, "move-node-to-workspace 5");
    assert_eq!(state.windows[&WindowId(2)].workspace, "5");
    assert!(state.windows[&WindowId(2)].is_hidden);

    run(&mut state, "workspace 5");
    assert_eq!(state.focus.workspace, "5");
    assert!(!state.windows[&WindowId(2)].is_hidden);
    assert!(state.windows[&WindowId(1)].is_hidden);

    run(&mut state, "workspace-back-and-forth");
    assert_eq!(state.focus.workspace, "1");
    assert!(!state.windows[&WindowId(1)].is_hidden);
    assert!(state.windows[&WindowId(2)].is_hidden);
}

#[test]
fn on_window_detected_floating_and_move_workspace() {
    let parsed = parse_config(
        r#"
        config-version = 2
        persistent-workspaces = ['1', '2', '3']

        [[on-window-detected]]
        if.app-id = 'calc'
        run = 'layout floating'

        [[on-window-detected]]
        if = 'test %{app-name} ~= spotify'
        run = ['move-node-to-workspace 3']
        "#,
    );
    assert!(parsed.errors.is_empty());
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(10, "calc", "Calculator"), false);
    state.add_window(snap(11, "spotify", "Spotify Premium"), false);

    assert_eq!(state.windows[&WindowId(10)].placement, WindowPlacement::Floating);
    assert_eq!(state.windows[&WindowId(11)].workspace, "3");
}

#[test]
fn modal_hotkeys_list_commands_and_disable_unhides_all() {
    let parsed = parse_config(aerospace_core::config::DEFAULT_CONFIG_TOML);
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "wt", "Terminal"), false);
    state.set_focus("1".into(), Some(WindowId(1)));
    apply_layout(&mut state);

    // Switch to service mode via hotkey, toggle floating, return to main.
    let out = trigger_hotkey(&mut state, "main", "alt-shift-semicolon");
    assert_eq!(out.exit_code, 0);
    assert_eq!(state.active_mode, "service");

    let out2 = trigger_hotkey(&mut state, "service", "f");
    assert_eq!(out2.exit_code, 0);
    assert_eq!(state.active_mode, "main");
    assert_eq!(state.windows[&WindowId(1)].placement, WindowPlacement::Floating);

    // list-windows --all --json returns valid JSON.
    let list = run(&mut state, "list-windows --all --json");
    assert_eq!(list.exit_code, 0);
    let json: serde_json::Value = serde_json::from_str(&list.stdout.join("\n")).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 1);
    assert_eq!(json[0]["window-id"], 1);

    // Switch away to hide window 1, then disable WM -> emits ShowWindow to unhide!
    run(&mut state, "workspace 2");
    assert!(state.windows[&WindowId(1)].is_hidden);
    state.drain_effects();
    run(&mut state, "enable off");
    let effects = state.drain_effects();
    assert!(effects
        .iter()
        .any(|e| matches!(e, PlatformEffect::ShowWindow { window_id } if *window_id == WindowId(1))));
}
