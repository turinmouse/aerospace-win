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

#[test]
fn niri_scrollable_strip_layout_animate_scroll_resize_and_move_mouse() {
    let cfg = parse_config(
        r#"
        config-version = 2
        default-root-container-layout = 'niri'
        gaps.inner.horizontal = 8
        gaps.inner.vertical = 8
        gaps.outer.left = 0
        gaps.outer.right = 0
        gaps.outer.top = 0
        gaps.outer.bottom = 0

        [niri]
        default-column-width = 0.5
        preset-column-widths = [0.333, 0.5, 0.667, 1.0]
        center-focused-column = 'on-overflow'
        animation-duration-ms = 180
        "#,
    )
    .config;

    let mon = MonitorInfo {
        id: 1,
        name: "Primary".to_string(),
        rect: Rect::new(0.0, 0.0, 3840.0, 2160.0),
        visible_rect: Rect::new(0.0, 0.0, 3840.0, 2160.0),
        is_main: true,
    };
    let mut state = WmState::new(cfg, None, vec![mon]);
    for id in 1..=3 {
        state.add_window(snap(id, &format!("app{id}"), &format!("Title {id}")), false);
    }
    // Focus column 0 (Window 1) and run initial layout (snaps without scroll animation).
    state.set_focus("1".to_string(), Some(WindowId(1)));
    state.refresh_model();
    apply_layout(&mut state);
    let init_effects = state.drain_effects();
    assert!(
        !init_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::AnimateScroll { .. })),
        "Initial Niri layout should snap, not animate"
    );
    // 2 half-width columns (1916 each + 8 gap = 3840) fill screen; column 2 (Window 3) is hidden off-right.
    assert!(!state.windows[&WindowId(1)].is_hidden);
    assert!(!state.windows[&WindowId(2)].is_hidden);
    assert!(state.windows[&WindowId(3)].is_hidden);
    let r1 = state.windows[&WindowId(1)].last_applied_physical_rect.unwrap();
    let r2 = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert!((r1.x - 0.0).abs() < 1e-6 && (r1.width - 1916.0).abs() < 1e-6);
    assert!((r2.x - 1924.0).abs() < 1e-6 && (r2.width - 1916.0).abs() < 1e-6);

    // Focus right -> Window 2 centers in viewport with Window 1 peeking left & Window 3 sliding in right!
    run(&mut state, "focus right");
    let scroll_effects = state.drain_effects();
    let anim = scroll_effects
        .iter()
        .find_map(|e| match e {
            PlatformEffect::AnimateScroll {
                moves,
                hide_after,
                duration_ms,
                ..
            } => Some((moves, hide_after, *duration_ms)),
            _ => None,
        })
        .expect("Expected AnimateScroll when Niri viewport shifts");
    assert_eq!(anim.2, 180);
    assert!(anim.1.is_empty()); // All 3 windows visible (W1 peeking left, W2 centered, W3 peeking right)
    assert_eq!(anim.0.len(), 3);
    assert!(anim.0.iter().any(|m| m.window_id == WindowId(3) && m.show_first));

    let r2_centered = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert!((r2_centered.x - 962.0).abs() < 1e-6);
    assert!(!state.windows[&WindowId(3)].is_hidden);

    // Focus right -> Window 3 slides into right half while Window 1 slides off-left into hide_after!
    run(&mut state, "focus right");
    let scroll2 = state.drain_effects();
    let anim2 = scroll2
        .iter()
        .find_map(|e| match e {
            PlatformEffect::AnimateScroll {
                moves, hide_after, ..
            } => Some((moves, hide_after)),
            _ => None,
        })
        .expect("Expected AnimateScroll when scrolling to column 3");
    assert!(anim2.1.contains(&WindowId(1)));
    assert!(state.windows[&WindowId(1)].is_hidden);
    assert!(!state.windows[&WindowId(3)].is_hidden);

    // Cycle preset column width: 0.5 -> 0.667 without shrinking siblings!
    run(&mut state, "resize width cycle");
    let r3_wide = state.windows[&WindowId(3)].last_applied_physical_rect.unwrap();
    let r2_unchanged = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert!(r3_wide.width > 2500.0);
    assert!((r2_unchanged.width - 1916.0).abs() < 1e-6);

    // Focus back left + move-mouse targets the post-scroll landing center (not old off-screen pos).
    let out = run(&mut state, "focus left");
    assert_eq!(out.exit_code, 0);
    let _ = state.drain_effects();
    run(&mut state, "focus left");
    let _ = state.drain_effects();
    run(&mut state, "move-mouse window-force-center");
    let mm_effects = state.drain_effects();
    let moved_to = mm_effects.iter().find_map(|e| match e {
        PlatformEffect::MoveMouse { to, .. } => Some(*to),
        _ => None,
    });
    assert!(moved_to.is_some());
    let pt = moved_to.unwrap();
    assert!(pt.x > 0.0 && pt.x < 1920.0);

    // Consume Window 2 into Window 1's column (`move left` -> vertical stack inside Niri column).
    run(&mut state, "focus right");
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
    let _ = state.drain_effects();
    run(&mut state, "move left");
    let consume_effects = state.drain_effects();
    let consume_anim = consume_effects
        .iter()
        .find_map(|e| match e {
            PlatformEffect::AnimateScroll { moves, .. } => Some(moves),
            _ => None,
        })
        .expect("Consuming a window into a Niri column should emit AnimateScroll");
    let w2_move = consume_anim
        .iter()
        .find(|m| m.window_id == WindowId(2))
        .expect("Expected Window 2 in consume animation");
    assert!(
        w2_move.from.height > w2_move.to.height + 500.0 && w2_move.to.y > w2_move.from.y + 500.0,
        "Consumed window should animate from full column height into stacked half-height slot"
    );
    let w3_enter = consume_anim
        .iter()
        .find(|m| m.window_id == WindowId(3))
        .expect("Expected Window 3 sliding in from right");
    assert!(
        w3_enter.from.x > w3_enter.to.x + 900.0,
        "Expected Window 3 to slide left into view (from={}, to={})",
        w3_enter.from.x,
        w3_enter.to.x
    );

    // Focusing vertically within the stacked column without changing geometry must NOT animate.
    run(&mut state, "focus up");
    let vertical_focus_effects = state.drain_effects();
    assert!(
        !vertical_focus_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::AnimateScroll { .. })),
        "Intra-column focus change with identical rects should not emit AnimateScroll"
    );
    run(&mut state, "focus down");
    let _ = state.drain_effects();

    // Root stays horizontal Niri, now with 2 columns: [Container(W1, W2), W3].
    let root_id = state.workspaces["1"].root_container;
    assert_eq!(state.containers[&root_id].layout, aerospace_core::model::Layout::Niri);
    assert_eq!(state.containers[&root_id].children.len(), 2);
    let r1_stacked = state.windows[&WindowId(1)].last_applied_physical_rect.unwrap();
    let r2_stacked = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert!((r1_stacked.x - r2_stacked.x).abs() < 1e-6);
    assert!(r2_stacked.y > r1_stacked.y);

    // Switching back to tiles/accordion EVEN while focused inside a stacked Niri sub-column
    // must cleanly switch the workspace root out of Niri mode AND flatten all windows to the new layout.
    run(&mut state, "layout accordion horizontal vertical");
    assert_eq!(
        state.containers[&root_id].layout,
        aerospace_core::model::Layout::Accordion
    );
    assert_eq!(state.containers[&root_id].children.len(), 3);
    run(&mut state, "layout tiles horizontal vertical");
    assert_eq!(
        state.containers[&root_id].layout,
        aerospace_core::model::Layout::Tiles
    );
    assert_eq!(state.containers[&root_id].children.len(), 3);

    // Switch back to h_niri, consume W2 into W1, then verify expel (`move right`) animates back to 3 columns.
    run(&mut state, "layout h_niri");
    assert_eq!(
        state.containers[&root_id].layout,
        aerospace_core::model::Layout::Niri
    );
    let _ = state.drain_effects();
    run(&mut state, "move left");
    assert_eq!(state.containers[&root_id].children.len(), 2);
    let _ = state.drain_effects();
    run(&mut state, "move right");
    let expel_effects = state.drain_effects();
    let expel_anim = expel_effects
        .iter()
        .find_map(|e| match e {
            PlatformEffect::AnimateScroll {
                moves, hide_after, ..
            } => Some((moves, hide_after)),
            _ => None,
        })
        .expect("Expelling a window out of a Niri column should emit AnimateScroll");
    assert!(
        expel_anim
            .0
            .iter()
            .any(|m| m.window_id == WindowId(2) && m.to.height > m.from.height + 500.0),
        "Expelled window should animate height expansion back to full column"
    );
    assert!(
        expel_anim
            .0
            .iter()
            .any(|m| m.window_id == WindowId(3) && m.to.x > m.from.x + 900.0),
        "Neighbor column W3 should slide right to make room for expelled W2"
    );
    assert_eq!(state.containers[&root_id].layout, aerospace_core::model::Layout::Niri);
    assert_eq!(state.containers[&root_id].children.len(), 3);

    // `layout niri horizontal vertical` toggles between h_niri and v_niri and resets scroll axis cleanly.
    run(&mut state, "focus right");
    let _ = state.drain_effects();
    run(&mut state, "layout niri horizontal vertical");
    let flip_effects = state.drain_effects();
    assert_eq!(
        state.containers[&root_id].orientation,
        aerospace_core::model::Orientation::Vertical
    );
    assert!(
        !flip_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::AnimateScroll { .. })),
        "Flipping h_niri to v_niri should snap cleanly without stale horizontal scroll animation"
    );
    run(&mut state, "layout niri horizontal vertical");
    assert_eq!(
        state.containers[&root_id].orientation,
        aerospace_core::model::Orientation::Horizontal
    );

    // OS-initiated foreground sync must update focus without echoing FocusWindow back to Win32.
    let _ = state.drain_effects();
    state.sync_os_focus("1".to_string(), WindowId(1));
    let os_sync_effects = state.drain_effects();
    assert_eq!(state.focus.window_id, Some(WindowId(1)));
    assert!(
        !os_sync_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::FocusWindow { .. })),
        "sync_os_focus must not emit PlatformEffect::FocusWindow to prevent OS focus ping-pong"
    );
}
