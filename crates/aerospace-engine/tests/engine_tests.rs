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

fn assert_rect_inside(rect: Rect, bounds: Rect, label: &str) {
    assert!(
        rect.width >= 1.0 && rect.height >= 1.0,
        "{label}: expected width/height >= 1.0, got {rect:?}"
    );
    assert!(
        rect.min_x() >= bounds.min_x() - 1e-6
            && rect.max_x() <= bounds.max_x() + 1e-6
            && rect.min_y() >= bounds.min_y() - 1e-6
            && rect.max_y() <= bounds.max_y() + 1e-6,
        "{label}: rect {rect:?} lies outside monitor visible_rect {bounds:?}"
    );
}

#[test]
fn bug2_asymmetric_tiles_weights_on_smaller_negative_x_monitor_stay_in_bounds() {
    let parsed = parse_config(
        r#"
        config-version = 2
        persistent-workspaces = ['1', '2']
        "#,
    );
    assert!(parsed.errors.is_empty());

    // Secondary 1080p monitor placed to the left (negative X), primary 4K monitor at X=0.
    // Note: sort_and_number_monitors orders by min_x, so small_mon gets id=1 and big_mon gets id=2.
    let small_mon = MonitorInfo {
        id: 1,
        name: "Left 1080p".into(),
        rect: Rect::new(-1920.0, 0.0, 1920.0, 1080.0),
        visible_rect: Rect::new(-1920.0, 0.0, 1920.0, 1040.0),
        is_main: false,
    };
    let big_mon = MonitorInfo {
        id: 2,
        name: "Primary 4K".into(),
        rect: Rect::new(0.0, 0.0, 3840.0, 2160.0),
        visible_rect: Rect::new(0.0, 0.0, 3840.0, 2120.0),
        is_main: true,
    };
    let mut state = WmState::new(parsed.config, None, vec![small_mon.clone(), big_mon.clone()]);

    // Main monitor (id=2) initially has workspace "2". Add 2 tiled windows and make weights strongly asymmetric.
    let big_ws = state.monitor_slot(2).unwrap().visible_workspace.clone();
    state.set_focus(big_ws.clone(), None);
    state.add_window(snap(1, "wt", "Wide"), false);
    state.add_window(snap(2, "code", "Narrow"), false);
    state.set_focus(big_ws.clone(), Some(WindowId(1)));
    apply_layout(&mut state);

    // Resize window 1 much wider than window 2 (weights ~3500 vs ~340 on 3840px wide monitor).
    run(&mut state, "resize width +1580");
    let r1_big = state.windows[&WindowId(1)].last_applied_physical_rect.unwrap();
    let r2_big = state.windows[&WindowId(2)].last_applied_physical_rect.unwrap();
    assert_rect_inside(r1_big, big_mon.visible_rect, "big mon w1");
    assert_rect_inside(r2_big, big_mon.visible_rect, "big mon w2");

    // Move this workspace to the smaller negative-X monitor (id=1).
    let out = run(&mut state, "move-workspace-to-monitor 1");
    assert_eq!(out.exit_code, 0);

    for wid in [WindowId(1), WindowId(2)] {
        let r = state.windows[&wid]
            .last_applied_physical_rect
            .expect("tiled window should have physical rect");
        assert_rect_inside(r, small_mon.visible_rect, &format!("after ws move w{}", wid.0));
    }

    // Now add a floating window on the big monitor, move it to the small monitor, and exit floating mode.
    let new_big_ws = state.monitor_slot(2).unwrap().visible_workspace.clone();
    state.set_focus(new_big_ws, None);
    let mut float_snap = snap(3, "notepad", "Float");
    float_snap.is_floating_heuristic = true;
    float_snap.rect = Rect::new(100.0, 100.0, 3000.0, 1800.0);
    state.add_window(float_snap, false);
    state.set_focus(state.windows[&WindowId(3)].workspace.clone(), Some(WindowId(3)));
    apply_layout(&mut state);

    let out = run(&mut state, "move-node-to-monitor --focus-follows-window 1");
    assert_eq!(out.exit_code, 0);

    // Projected floating window should also fit inside the smaller monitor.
    let proj = state.windows[&WindowId(3)].floating_rect.unwrap();
    assert_rect_inside(proj, small_mon.visible_rect, "projected floating w3");

    // Exit floating mode (`layout tiling`): all 3 tiled windows must stay strictly inside small_mon.
    let out = run(&mut state, "layout tiling");
    assert_eq!(out.exit_code, 0);
    assert!(matches!(
        state.windows[&WindowId(3)].placement,
        WindowPlacement::Tiled(_)
    ));
    for wid in [WindowId(1), WindowId(2), WindowId(3)] {
        let w = &state.windows[&wid];
        assert!(!w.is_hidden, "w{} should not be hidden", wid.0);
        let r = w
            .last_applied_physical_rect
            .expect("tiled window should have physical rect");
        assert_rect_inside(r, small_mon.visible_rect, &format!("after unfloat w{}", wid.0));
    }
}

#[test]
fn bug2_dragged_floating_window_transfers_to_target_monitor_before_tiling() {
    let parsed = parse_config(aerospace_core::config::DEFAULT_CONFIG_TOML);
    let monitors = two_monitors();
    let mon2 = monitors[1].clone();
    let mut state = WmState::new(parsed.config, None, monitors);

    // Create a floating window on Monitor 1 (workspace "1").
    let mut float_snap = snap(10, "calc", "Calculator");
    float_snap.is_floating_heuristic = true;
    float_snap.rect = Rect::new(200.0, 200.0, 600.0, 400.0);
    state.add_window(float_snap, false);
    state.set_focus("1".into(), Some(WindowId(10)));
    apply_layout(&mut state);

    let mon2_ws = state.monitor_slot(2).unwrap().visible_workspace.clone();
    assert_eq!(state.windows[&WindowId(10)].workspace, "1");

    // User drags the floating window onto Monitor 2 (rect centered inside mon2).
    let dragged_rect = Rect::new(2100.0, 200.0, 600.0, 400.0);
    state.update_window_metadata(WindowId(10), None, Some(dragged_rect), None);
    apply_layout(&mut state);

    assert_eq!(
        state.windows[&WindowId(10)].workspace, mon2_ws,
        "Dragged floating window should transfer to Monitor 2's visible workspace"
    );
    assert_eq!(state.focus.workspace, mon2_ws);
    assert_eq!(state.focus.monitor_id, 2);

    // Exit floating mode -> should tile on Monitor 2 and lie strictly within Monitor 2's visible_rect.
    let out = run(&mut state, "layout tiling");
    assert_eq!(out.exit_code, 0);
    let w = &state.windows[&WindowId(10)];
    assert!(matches!(w.placement, WindowPlacement::Tiled(_)));
    assert_eq!(w.workspace, mon2_ws);
    assert!(!w.is_hidden);
    let r = w
        .last_applied_physical_rect
        .expect("un-floated window should have physical rect");
    assert_rect_inside(r, mon2.visible_rect, "dragged then tiled w10");
}

#[test]
fn bug2_move_floating_window_to_monitor_then_unfloat_across_layouts() {
    for (layout_name, layout_cmd) in [
        ("tiles", "layout tiles"),
        ("accordion", "layout accordion"),
        ("niri", "layout h_niri"),
    ] {
        for focus_follows in [false, true] {
            let parsed = parse_config(
                r#"
                config-version = 2
                persistent-workspaces = ['1', '2']
                [niri]
                default-column-width = 0.5
                center-focused-column = 'on-overflow'
                animation-duration-ms = 180
                "#,
            );
            let monitors = two_monitors();
            let mon2 = monitors[1].clone();
            let mut state = WmState::new(parsed.config, None, monitors);

            let mon2_ws = state.monitor_slot(2).unwrap().visible_workspace.clone();
            let mon2_root = state.workspaces[&mon2_ws].root_container;

            // Set Monitor 2 workspace to the layout under test.
            state.set_focus(mon2_ws.clone(), None);
            let _ = run(&mut state, &format!("{layout_cmd} --root"));

            // For Niri, populate 3 windows, scroll to produce a non-zero scroll_offset,
            // then remove all windows so the Niri container is emptied with stale scroll state.
            if layout_name == "niri" {
                for id in 100..=102 {
                    state.add_window(snap(id, "tmp", &format!("Tmp {id}")), false);
                }
                state.set_focus(mon2_ws.clone(), Some(WindowId(100)));
                apply_layout(&mut state);
                run(&mut state, "focus right");
                run(&mut state, "focus right");
                assert!(
                    state.containers[&mon2_root].scroll_offset > 0.0,
                    "Expected non-zero scroll_offset before emptying Niri container"
                );
                for id in 100..=102 {
                    state.remove_window(WindowId(id));
                }
                apply_layout(&mut state);
                assert_eq!(
                    state.containers[&mon2_root].scroll_offset, 0.0,
                    "Empty Niri container should reset scroll_offset to 0.0"
                );
                assert!(
                    !state.containers[&mon2_root].niri_scroll_initialized,
                    "Empty Niri container should reset niri_scroll_initialized"
                );
            }

            // Create a floating window on Monitor 1 (workspace "1").
            state.set_focus("1".into(), None);
            let mut float_snap = snap(50, "notepad", "FloatWin");
            float_snap.is_floating_heuristic = true;
            float_snap.rect = Rect::new(100.0, 100.0, 800.0, 600.0);
            state.add_window(float_snap, false);
            state.set_focus("1".into(), Some(WindowId(50)));
            apply_layout(&mut state);
            state.drain_effects();

            let move_cmd = if focus_follows {
                "move-node-to-monitor --focus-follows-window 2"
            } else {
                "move-node-to-monitor 2"
            };
            let out = run(&mut state, move_cmd);
            assert_eq!(out.exit_code, 0);
            assert_eq!(state.windows[&WindowId(50)].workspace, mon2_ws);
            state.drain_effects();

            let tile_cmd = if focus_follows {
                "layout tiling"
            } else {
                "layout tiling --window-id 50"
            };
            let out = run(&mut state, tile_cmd);
            assert_eq!(out.exit_code, 0);

            let w = &state.windows[&WindowId(50)];
            assert!(
                matches!(w.placement, WindowPlacement::Tiled(_)),
                "layout={layout_name} focus_follows={focus_follows}: expected Tiled"
            );
            assert!(
                !w.is_hidden,
                "layout={layout_name} focus_follows={focus_follows}: expected !is_hidden"
            );
            let r = w
                .last_applied_physical_rect
                .expect("un-floated window should have physical rect");
            assert_rect_inside(
                r,
                mon2.visible_rect,
                &format!("layout={layout_name} focus_follows={focus_follows}"),
            );
        }
    }
}

#[test]
fn niri_dual_monitor_seam_clips_right_column_instead_of_leaving_blank_half() {
    let cfg = parse_config(
        r#"
        config-version = 2
        default-root-container-layout = 'niri'
        persistent-workspaces = ['1', '2']
        gaps.inner.horizontal = 8
        gaps.inner.vertical = 8
        gaps.outer.left = 0
        gaps.outer.right = 0
        gaps.outer.top = 0
        gaps.outer.bottom = 0

        [niri]
        default-column-width = 0.5
        center-focused-column = 'on-overflow'
        animation-duration-ms = 180
        "#,
    )
    .config;

    let mon1 = MonitorInfo {
        id: 1,
        name: "LeftMon".into(),
        rect: Rect::new(0.0, 0.0, 2560.0, 1600.0),
        visible_rect: Rect::new(0.0, 0.0, 2560.0, 1552.0),
        is_main: true,
    };
    let mon2 = MonitorInfo {
        id: 2,
        name: "RightMon".into(),
        rect: Rect::new(2560.0, 0.0, 2560.0, 1440.0),
        visible_rect: Rect::new(2560.0, 0.0, 2560.0, 1392.0),
        is_main: false,
    };

    let mut state = WmState::new(cfg, None, vec![mon1.clone(), mon2]);
    for id in 1..=4 {
        state.add_window(snap(id, "term", &format!("Win {id}")), false);
    }
    // Widen Col 1 (Window 2) to ~0.78 so Col 0 (0.5) + Col 1 (0.78) overflows mon1's right seam.
    let root = state.workspaces["1"].root_container;
    state
        .containers
        .get_mut(&root)
        .unwrap()
        .niri_fractions
        .insert(aerospace_engine::tree::TilingChild::Window(WindowId(2)), 0.78);

    state.set_focus("1".into(), Some(WindowId(1)));
    apply_layout(&mut state);
    state.drain_effects();

    // Col 1 must NOT be hidden leaving the right half of mon1 blank, and must not bleed onto mon2.
    assert!(
        !state.windows[&WindowId(2)].is_hidden,
        "Right neighbor column on dual-monitor seam should stay visible instead of leaving right half blank"
    );
    let r2 = state.windows[&WindowId(2)]
        .last_applied_physical_rect
        .expect("Right neighbor column should have a physical rect");
    assert_rect_inside(r2, mon1.visible_rect, "clipped right neighbor on mon1");
    assert!(
        (r2.max_x() - mon1.visible_rect.max_x()).abs() < 2.0,
        "Clipped right neighbor should reach mon1 right edge, got {r2:?}"
    );

    // Focusing Col 1 restores its full ~78% width cleanly.
    run(&mut state, "focus right");
    let r2_focused = state.windows[&WindowId(2)]
        .last_applied_physical_rect
        .expect("Focused Col 1 should have physical rect");
    assert!(
        r2_focused.width > 1900.0,
        "Focused Col 1 should restore full ~78% width, got {}",
        r2_focused.width
    );

    // Focusing Col 2 (0.5, centered by on-overflow) must still show Col 3 (0.5) on the right without bleeding onto mon2.
    run(&mut state, "focus right");
    assert!(
        !state.windows[&WindowId(4)].is_hidden,
        "Col 3 should stay visible on right when Col 2 is centered on dual-monitor seam"
    );
    let r4 = state.windows[&WindowId(4)]
        .last_applied_physical_rect
        .expect("Col 3 should have physical rect");
    assert_rect_inside(r4, mon1.visible_rect, "clipped Col 3 on mon1");
}

fn temp_layout_file(test_name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aerospace-win-test-{}-{}",
        std::process::id(),
        test_name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("layout-state.json")
}

#[test]
fn auto_save_writes_only_after_idle_duration_with_valid_saved_layout() {
    use aerospace_engine::persistence::{LayoutAutoSaver, SavedLayout, SAVED_LAYOUT_VERSION};
    use std::time::{Duration, Instant};

    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1', '2', '3']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(10, "wt", "Terminal"), false);
    state.add_window(snap(20, "code", "Editor"), false);
    apply_layout(&mut state);

    let path = temp_layout_file("writes_after_idle");
    let idle = Duration::from_secs(5);
    let t0 = Instant::now();
    let mut saver = LayoutAutoSaver::new(idle, None);

    saver.observe(&state, t0);
    assert_eq!(saver.time_until_flush(t0), Some(idle));
    assert!(!saver.flush_if_ready(t0 + Duration::from_secs(4), &path).unwrap());
    assert!(!path.exists(), "must not write before idle_duration elapses");

    assert!(saver.flush_if_ready(t0 + idle, &path).unwrap());
    assert!(path.exists(), "must write once idle_duration elapses");
    assert_eq!(saver.time_until_flush(t0 + idle), None);

    let raw = std::fs::read_to_string(&path).unwrap();
    let decoded: SavedLayout = serde_json::from_str(&raw).unwrap();
    assert_eq!(decoded.version, SAVED_LAYOUT_VERSION);
    assert_eq!(decoded, SavedLayout::from_state(&state));
    // Empty non-visible persistent workspaces ('2', '3') are omitted; visible '1' is preserved.
    assert_eq!(decoded.workspaces.len(), 1);
    assert_eq!(decoded.workspaces[0].name, "1");
    assert_eq!(decoded.workspaces[0].root.children.len(), 2);

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn auto_save_does_not_rewrite_unchanged_layout() {
    use aerospace_engine::persistence::LayoutAutoSaver;
    use std::time::{Duration, Instant};

    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "wt", "Terminal"), false);
    apply_layout(&mut state);

    let path = temp_layout_file("no_rewrite_unchanged");
    let idle = Duration::from_secs(5);
    let t0 = Instant::now();
    let mut saver = LayoutAutoSaver::new(idle, None);

    saver.observe(&state, t0);
    assert!(saver.flush_if_ready(t0 + idle, &path).unwrap());
    let first_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();

    // Remove the file to prove a second flush does not touch disk at all.
    std::fs::remove_file(&path).unwrap();
    let t1 = t0 + Duration::from_secs(10);
    saver.observe(&state, t1);
    assert_eq!(saver.time_until_flush(t1), None);
    assert!(!saver.flush_if_ready(t1 + idle, &path).unwrap());
    assert!(!path.exists(), "unchanged layout must not rewrite file");

    // Re-observing repeatedly after another idle interval still does not write.
    let t2 = t1 + Duration::from_secs(20);
    saver.observe(&state, t2);
    assert!(!saver.flush_if_ready(t2 + idle, &path).unwrap());
    assert!(!path.exists());
    let _ = first_mtime;

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn auto_save_change_resets_timer_and_revert_cancels_pending_write() {
    use aerospace_engine::persistence::LayoutAutoSaver;
    use std::time::{Duration, Instant};

    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "wt", "Terminal"), false);
    apply_layout(&mut state);

    let path = temp_layout_file("reset_and_revert");
    let idle = Duration::from_secs(5);
    let t0 = Instant::now();
    let mut saver = LayoutAutoSaver::new(idle, None);

    // Save initial state.
    saver.observe(&state, t0);
    assert!(saver.flush_if_ready(t0 + idle, &path).unwrap());

    // Mutate layout at t1 -> timer starts.
    let t1 = t0 + Duration::from_secs(6);
    state.add_window(snap(2, "code", "Editor"), false);
    apply_layout(&mut state);
    saver.observe(&state, t1);
    assert_eq!(saver.time_until_flush(t1), Some(idle));

    // Mutate again at t1 + 3s -> timer resets to full idle duration from t2.
    let t2 = t1 + Duration::from_secs(3);
    state.add_window(snap(3, "chrome", "Browser"), false);
    apply_layout(&mut state);
    saver.observe(&state, t2);
    assert_eq!(saver.time_until_flush(t2), Some(idle));
    // At t1 + 5s (only 2s after t2), must NOT flush yet.
    assert!(!saver.flush_if_ready(t1 + idle, &path).unwrap());

    // Revert back to the already-saved layout -> pending write is cancelled.
    let t3 = t2 + Duration::from_secs(2);
    state.remove_window(WindowId(3));
    state.remove_window(WindowId(2));
    apply_layout(&mut state);
    saver.observe(&state, t3);
    assert_eq!(saver.time_until_flush(t3), None);
    assert!(!saver.flush_if_ready(t3 + idle, &path).unwrap());

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn auto_save_with_initial_saved_matching_disk_does_not_rewrite() {
    use aerospace_engine::persistence::{serialize_layout, LayoutAutoSaver};
    use std::time::{Duration, Instant};

    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);
    state.add_window(snap(1, "wt", "Terminal"), false);
    apply_layout(&mut state);

    let existing_json = serialize_layout(&state).unwrap();
    let path = temp_layout_file("initial_saved_matches");
    let idle = Duration::from_secs(5);
    let t0 = Instant::now();

    let mut saver = LayoutAutoSaver::new(idle, Some(existing_json));
    saver.observe(&state, t0);
    assert_eq!(saver.time_until_flush(t0), None);
    assert!(!saver.flush_if_ready(t0 + idle, &path).unwrap());
    assert!(
        !path.exists(),
        "fresh saver initialized with matching disk JSON must not rewrite file"
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn minimized_while_hidden_on_inactive_workspace_clears_hidden_and_emits_show() {
    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1', '2']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);

    state.add_window(snap(1, "wt", "Terminal"), false);
    assert_eq!(run(&mut state, "workspace 2").exit_code, 0);
    state.add_window(snap(2, "chrome", "Browser"), false);
    let mut floating = snap(3, "chrome", "Popup");
    floating.is_floating_heuristic = true;
    state.add_window(floating, false);
    apply_layout(&mut state);

    assert_eq!(run(&mut state, "workspace 1").exit_code, 0);
    assert!(state.windows[&WindowId(2)].is_hidden);
    assert!(state.windows[&WindowId(3)].is_hidden);
    state.pending_effects.clear();

    state.update_window_metadata(WindowId(2), None, None, Some(true));
    state.update_window_metadata(WindowId(3), None, None, Some(true));
    apply_layout(&mut state);

    assert!(
        !state.windows[&WindowId(2)].is_hidden,
        "minimized tiled window must not stay SW_HIDE hidden off the taskbar"
    );
    assert!(
        !state.windows[&WindowId(3)].is_hidden,
        "minimized floating window must not stay SW_HIDE hidden off the taskbar"
    );
    assert!(
        state
            .pending_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::ShowWindow { window_id } if *window_id == WindowId(2))),
        "must emit ShowWindow so Win32 restores taskbar visibility for minimized window 2"
    );
    assert!(
        state
            .pending_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::ShowWindow { window_id } if *window_id == WindowId(3))),
        "must emit ShowWindow so Win32 restores taskbar visibility for minimized window 3"
    );
}

#[test]
fn cross_monitor_workspace_switch_and_move_centers_mouse_on_focused_window() {
    let parsed = parse_config(
        r#"
        config-version = 2
        persistent-workspaces = ['1', '2', '3']
        on-focused-monitor-changed = ['move-mouse window-force-center', 'move-mouse monitor-lazy-center']
        [workspace-to-monitor-force-assignment]
        1 = 'main'
        2 = 'secondary'
        3 = 'secondary'
        "#,
    );
    assert!(parsed.errors.is_empty(), "errors: {:?}", parsed.errors);
    let mut state = WmState::new(parsed.config, None, two_monitors());

    state.add_window(snap(1, "wt", "Terminal"), false);
    assert_eq!(run(&mut state, "workspace 2").exit_code, 0);
    state.add_window(snap(2, "chrome", "Left"), false);
    state.add_window(snap(3, "code", "Right"), false);
    apply_layout(&mut state);

    // Switch back to monitor 1 (ws 1), then switch to monitor 2 (ws 2) where Right window (id=3) is focused.
    assert_eq!(run(&mut state, "workspace 1").exit_code, 0);
    state.pending_effects.clear();
    assert_eq!(run(&mut state, "workspace 2").exit_code, 0);

    let last_move = state.pending_effects.iter().rev().find_map(|e| match e {
        PlatformEffect::MoveMouse { to, .. } => Some(*to),
        _ => None,
    });
    let win3_center = state.windows[&WindowId(3)]
        .last_applied_physical_rect
        .expect("window 3 rect")
        .center();
    assert_eq!(
        last_move,
        Some(win3_center),
        "switching to populated workspace on another monitor must center cursor on focused window"
    );

    // Switching from monitor 1 to empty workspace 3 on monitor 2 falls back to monitor center.
    assert_eq!(run(&mut state, "workspace 1").exit_code, 0);
    state.pending_effects.clear();
    assert_eq!(run(&mut state, "workspace 3").exit_code, 0);
    let empty_move = state.pending_effects.iter().rev().find_map(|e| match e {
        PlatformEffect::MoveMouse { to, .. } => Some(*to),
        _ => None,
    });
    assert_eq!(
        empty_move,
        Some(two_monitors()[1].visible_rect.center()),
        "switching to empty workspace on another monitor must fall back to monitor center"
    );

    // Moving focused workspace to the other monitor must fire on-focused-monitor-changed
    // and center cursor on the window's NEW physical rect on the destination monitor.
    let parsed2 = parse_config(
        r#"
        config-version = 2
        persistent-workspaces = ['1', '2']
        on-focused-monitor-changed = ['move-mouse window-force-center', 'move-mouse monitor-lazy-center']
        "#,
    );
    let mut state2 = WmState::new(parsed2.config, None, two_monitors());
    state2.add_window(snap(10, "wt", "Solo"), false);
    apply_layout(&mut state2);
    state2.pending_effects.clear();
    assert_eq!(run(&mut state2, "move-workspace-to-monitor --wrap-around next").exit_code, 0);
    let moved_pos = state2.pending_effects.iter().rev().find_map(|e| match e {
        PlatformEffect::MoveMouse { to, .. } => Some(*to),
        _ => None,
    });
    let win10_new_center = state2.windows[&WindowId(10)]
        .last_applied_physical_rect
        .expect("window 10 rect on monitor 2")
        .center();
    assert!(
        two_monitors()[1].rect.contains(win10_new_center),
        "window 10 must be laid out on monitor 2"
    );
    assert_eq!(
        moved_pos,
        Some(win10_new_center),
        "move-workspace-to-monitor must move cursor to window's new center on destination monitor"
    );
}

#[test]
fn restore_layout_rebuilds_workspaces_floating_and_visible_monitors() {
    use aerospace_engine::persistence::{deserialize_layout, restore_layout, serialize_layout};

    let cfg = r#"
        config-version = 2
        persistent-workspaces = ['1', '2', '3']
        [workspace-to-monitor-force-assignment]
        1 = 'main'
        2 = 'secondary'
        3 = 'secondary'
    "#;
    let parsed = parse_config(cfg);
    let mut orig = WmState::new(parsed.config.clone(), None, two_monitors());
    orig.add_window(snap(101, "wt", "Terminal"), false);
    assert_eq!(run(&mut orig, "workspace 2").exit_code, 0);
    orig.add_window(snap(102, "chrome", "Browser"), false);
    orig.set_focus("2".into(), Some(WindowId(102)));
    assert_eq!(run(&mut orig, "layout h_accordion").exit_code, 0);
    let mut fl = snap(103, "shottr", "Overlay");
    fl.is_floating_heuristic = true;
    fl.rect = Rect::new(2700.0, 200.0, 500.0, 400.0);
    orig.add_window(fl, false);
    apply_layout(&mut orig);

    let json = serialize_layout(&orig).expect("serialize layout");

    // Simulate daemon restart: fresh state discovers all live windows on default ws 1.
    // Window 101 keeps exact HWND; window 102 gets a new HWND (999) with same bundle+title;
    // window 103 keeps exact HWND; window 200 is a newly opened unmatched window.
    let mut fresh = WmState::new(parsed.config, None, two_monitors());
    fresh.add_window(snap(101, "wt", "Terminal"), true);
    fresh.add_window(snap(999, "chrome", "Browser"), true);
    fresh.add_window(snap(103, "shottr", "Overlay"), true);
    fresh.add_window(snap(200, "notepad", "NewNote"), true);

    let saved = deserialize_layout(&json).expect("deserialize layout");
    let restored = restore_layout(&mut fresh, &saved);
    apply_layout(&mut fresh);

    assert_eq!(restored, 3);
    assert_eq!(fresh.windows[&WindowId(101)].workspace, "1");
    assert_eq!(fresh.windows[&WindowId(999)].workspace, "2");
    assert_eq!(fresh.windows[&WindowId(103)].workspace, "2");
    assert_eq!(fresh.windows[&WindowId(103)].placement, WindowPlacement::Floating);
    assert_eq!(
        fresh.windows[&WindowId(103)].floating_rect,
        Some(Rect::new(2700.0, 200.0, 500.0, 400.0))
    );
    assert_eq!(fresh.windows[&WindowId(200)].workspace, "1");
    assert_eq!(fresh.monitors[0].visible_workspace, "1");
    assert_eq!(fresh.monitors[1].visible_workspace, "2");

    let ws2_root = fresh.workspaces["2"].root_container;
    assert_eq!(fresh.containers[&ws2_root].layout, aerospace_core::model::Layout::Accordion);
}

#[test]
fn switching_or_moving_to_unheld_workspace_stays_on_current_monitor() {
    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1', '2', '8', '9']\n");
    let mut state = WmState::new(parsed.config, None, two_monitors());

    // Monitor 1 holds ws 1 (with window 1), Monitor 2 holds ws 2 (with window 2).
    state.add_window(snap(1, "wt", "Mon1Win"), false);
    assert_eq!(run(&mut state, "workspace 2").exit_code, 0);
    state.add_window(snap(2, "chrome", "Mon2Win"), false);
    state.set_focus("2".into(), Some(WindowId(2)));
    assert_eq!(state.focus.monitor_id, 2);

    // Move window 2 from ws 2 -> unheld ws 9 while on Monitor 2: ws 9 must stay on Monitor 2.
    assert_eq!(run(&mut state, "move-node-to-workspace 9").exit_code, 0);
    assert_eq!(state.workspaces["9"].monitor_id, 2);

    // Switch to ws 9 (on Monitor 2), then switch 9 -> unheld empty ws 8: must stay on Monitor 2.
    assert_eq!(run(&mut state, "workspace 9").exit_code, 0);
    assert_eq!(state.focus.monitor_id, 2);
    assert_eq!(run(&mut state, "workspace 8").exit_code, 0);
    assert_eq!(state.focus.monitor_id, 2);
    assert_eq!(state.workspaces["8"].monitor_id, 2);

    // Switching to ws 1 (held by Monitor 1 with window 1) MUST jump to Monitor 1.
    assert_eq!(run(&mut state, "workspace 1").exit_code, 0);
    assert_eq!(state.focus.monitor_id, 1);
}

#[test]
fn empty_workspace_emits_focus_empty_and_pick_stub_prefers_non_empty() {
    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1', '2', '3', '4']\n");
    let mut state = WmState::new(parsed.config, None, two_monitors());

    state.add_window(snap(1, "wt", "Win1"), false);
    apply_layout(&mut state);
    state.pending_effects.clear();

    // Switching to empty ws 3 emits FocusEmptyWorkspace so OS foreground leaves previous apps.
    assert_eq!(run(&mut state, "workspace 3").exit_code, 0);
    assert!(
        state
            .pending_effects
            .iter()
            .any(|e| matches!(e, PlatformEffect::FocusEmptyWorkspace)),
        "switching to an empty workspace must emit FocusEmptyWorkspace"
    );

    // On Monitor 1, ws 1 is non-empty and invisible while ws 4 is empty;
    // pick_stub_workspace must prefer non-empty ws 1 over empty ws 4.
    assert_eq!(state.pick_stub_workspace(1, "3"), "1");
}

#[test]
fn update_monitors_hotplug_and_swap_preserves_distinct_monitor_workspaces() {
    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1', '2', '3', '8']\n");
    let laptop = MonitorInfo {
        id: 1,
        name: "Laptop".into(),
        rect: Rect::new(0.0, 0.0, 2560.0, 1600.0),
        visible_rect: Rect::new(0.0, 48.0, 2560.0, 1552.0),
        is_main: true,
    };
    let external_top = MonitorInfo {
        id: 2,
        name: "External".into(),
        rect: Rect::new(-469.0, -2160.0, 3840.0, 2160.0),
        visible_rect: Rect::new(-469.0, -2112.0, 3840.0, 2112.0),
        is_main: false,
    };

    // Start with 1 monitor (laptop only), then hotplug external monitor on top-left (becomes id=1).
    let mut state = WmState::new(parsed.config.clone(), None, vec![laptop.clone()]);
    state.add_window(snap(1, "wt", "Term"), false);
    apply_layout(&mut state);

    state.update_monitors(vec![laptop.clone(), external_top.clone()]);
    assert_eq!(state.monitors.len(), 2);
    let m0_ws = state.monitors[0].visible_workspace.clone();
    let m1_ws = state.monitors[1].visible_workspace.clone();
    assert_ne!(
        m0_ws, m1_ws,
        "hotplugged monitors must never share the same visible workspace"
    );
    assert_eq!(state.workspaces[&m0_ws].monitor_id, state.monitors[0].info.id);
    assert_eq!(state.workspaces[&m1_ws].monitor_id, state.monitors[1].info.id);

    // Swap two monitors' positions: neither monitor's workspaces may collapse onto the other.
    let mut state2 = WmState::new(parsed.config, None, two_monitors());
    state2.add_window(snap(10, "wt", "LeftWin"), false);
    assert_eq!(run(&mut state2, "workspace 2").exit_code, 0);
    state2.add_window(snap(20, "chrome", "RightWin"), false);
    let swapped = vec![
        MonitorInfo {
            id: 1,
            name: "Secondary LG".into(),
            rect: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            visible_rect: Rect::new(0.0, 0.0, 1920.0, 1040.0),
            is_main: false,
        },
        MonitorInfo {
            id: 2,
            name: "Primary Dell".into(),
            rect: Rect::new(1920.0, 0.0, 1920.0, 1080.0),
            visible_rect: Rect::new(1920.0, 0.0, 1920.0, 1040.0),
            is_main: true,
        },
    ];
    state2.update_monitors(swapped);
    assert_ne!(
        state2.monitors[0].visible_workspace,
        state2.monitors[1].visible_workspace
    );
    assert_ne!(
        state2.workspaces["1"].monitor_id,
        state2.workspaces["2"].monitor_id,
        "swapping monitors must not collapse both monitors' workspaces onto one monitor"
    );
}

#[test]
fn focus_direction_navigates_between_tiled_and_floating_windows_and_respects_ignore_floating() {
    let parsed = parse_config("config-version = 2\npersistent-workspaces = ['1']\n");
    let mut state = WmState::new(parsed.config, None, vec![two_monitors()[0].clone()]);

    // Two Chrome windows on workspace 1: side-by-side initially, then float the right one.
    state.add_window(snap(1, "chrome", "Chrome Left"), false);
    state.add_window(snap(2, "chrome", "Chrome Right"), false);
    apply_layout(&mut state);
    state.set_focus("1".into(), Some(WindowId(2)));
    assert_eq!(run(&mut state, "layout floating").exit_code, 0);
    apply_layout(&mut state);
    assert_eq!(state.windows[&WindowId(2)].placement, WindowPlacement::Floating);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));

    // Floating Chrome 2 sits on the right half; `focus left` switches to tiled Chrome 1.
    assert_eq!(run(&mut state, "focus left").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(1)));
    // From tiled Chrome 1, `focus right` switches back to floating Chrome 2.
    assert_eq!(run(&mut state, "focus right").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));

    // Move floating Chrome 2 to an inset centered rect on top of tiled Chrome 1.
    state.update_window_metadata(WindowId(2), None, Some(Rect::new(460.0, 220.0, 1000.0, 600.0)), None);
    // Co-centered: any cardinal direction from floating escapes to tiled, and tiled can re-enter.
    assert_eq!(run(&mut state, "focus up").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(1)));
    assert_eq!(run(&mut state, "focus down").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
    assert_eq!(run(&mut state, "focus left").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(1)));

    // Add a second tiled window (now tiled [1 (left), 3 (right)]) and keep floating 2 in the middle.
    state.add_window(snap(3, "chrome", "Chrome Far Right"), false);
    apply_layout(&mut state);
    state.update_window_metadata(WindowId(2), None, Some(Rect::new(760.0, 220.0, 400.0, 600.0)), None);
    state.set_focus("1".into(), Some(WindowId(1)));

    // Default `focus right` visits floating 2 in between tiled 1 and tiled 3: 1 -> 2 -> 3.
    assert_eq!(run(&mut state, "focus right").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
    assert_eq!(run(&mut state, "focus right").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(3)));
    assert_eq!(run(&mut state, "focus left").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
    assert_eq!(run(&mut state, "focus left").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(1)));

    // `--ignore-floating` skips floating 2 and jumps straight from tiled 1 to tiled 3.
    assert_eq!(run(&mut state, "focus --ignore-floating right").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(3)));
    assert_eq!(run(&mut state, "focus --ignore-floating left").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(1)));

    // Workspace with only floating windows still navigates between them with directional focus.
    state.set_focus("1".into(), Some(WindowId(1)));
    assert_eq!(run(&mut state, "layout floating").exit_code, 0);
    state.set_focus("1".into(), Some(WindowId(3)));
    assert_eq!(run(&mut state, "layout floating").exit_code, 0);
    apply_layout(&mut state);
    state.update_window_metadata(WindowId(1), None, Some(Rect::new(100.0, 100.0, 400.0, 400.0)), None);
    state.update_window_metadata(WindowId(2), None, Some(Rect::new(700.0, 100.0, 400.0, 400.0)), None);
    state.update_window_metadata(WindowId(3), None, Some(Rect::new(700.0, 600.0, 400.0, 400.0)), None);
    state.set_focus("1".into(), Some(WindowId(1)));
    assert_eq!(run(&mut state, "focus right").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
    assert_eq!(run(&mut state, "focus down").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(3)));
    assert_eq!(run(&mut state, "focus up").exit_code, 0);
    assert_eq!(state.focus.window_id, Some(WindowId(2)));
}
