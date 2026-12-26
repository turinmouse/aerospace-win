use aerospace_core::command::{parse_cmd_args, CmdArgs, ParseOptions};
use aerospace_core::config::{
    parse_config, parse_config_with_env, DynamicConfigValue, OnWindowDetectedCondition,
    DEFAULT_CONFIG_TOML,
};
use aerospace_core::keys::{KeyCode, KeyMappingPreset};
use aerospace_core::model::{
    compare_logical, Layout, MonitorDescription, MonitorInfo, Rect, WorkspaceName,
};
use aerospace_core::shell::parse_shell_expr;
use indexmap::IndexMap;
use std::cmp::Ordering;

#[test]
fn upstream_default_config_parses_cleanly() {
    let res = parse_config(DEFAULT_CONFIG_TOML);
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert!(res.warnings.is_empty(), "warnings: {:?}", res.warnings);
    assert!(!res.prevent_config_reload);
    assert_eq!(res.config.config_version, 2);
    assert!(res.config.modes.contains_key("main"));
    assert!(res.config.modes.contains_key("service"));
    assert_eq!(res.config.accordion_padding, 30);
    assert!(res.config.persistent_workspaces.contains("1"));
    assert!(res.config.persistent_workspaces.contains("Z"));
}

#[test]
fn upstream_i3_like_config_parses_cleanly() {
    let content = include_str!("fixtures/i3-like-config-example.toml");
    let res = parse_config(content);
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert!(res.warnings.is_empty(), "warnings: {:?}", res.warnings);
    assert!(!res.config.enable_normalization_flatten_containers);
    assert!(!res.config.enable_normalization_opposite_orientation_for_nested_containers);
    assert!(res.config.modes.contains_key("main"));
    assert!(res.config.modes.contains_key("resize"));
}

#[test]
fn empty_config_parses_with_v1_warning() {
    let res = parse_config("");
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert_eq!(res.warnings.len(), 1);
    assert_eq!(res.config.config_version, 1);
    assert!(!res.prevent_config_reload);
}

#[test]
fn v1_derives_persistent_workspaces_and_forbids_explicit_key() {
    let res = parse_config(
        r#"
        [workspace-to-monitor-force-assignment]
        9 = 'main'
        [mode.main.binding]
        alt-1 = 'workspace 1'
        alt-shift-2 = 'move-node-to-workspace 2'
        "#,
    );
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    let ws: Vec<&str> = res.config.persistent_workspaces.iter().map(|s| s.as_str()).collect();
    assert_eq!(ws, vec!["1", "2", "9"]);

    let res_err = parse_config("persistent-workspaces = ['1']");
    assert!(!res_err.errors.is_empty());
}

#[test]
fn deprecated_keys_and_aliases() {
    let ok = parse_config(
        r#"
        config-version = 2
        after-login-command = []
        non-empty-workspaces-root-containers-layout-on-startup = 'smart'
        default-root-container-layout = 'list'
        [mode.main.binding]
        alt-slash = 'layout list h_list v_list'
        "#,
    );
    assert!(ok.errors.is_empty(), "errors: {:?}", ok.errors);
    assert_eq!(ok.config.default_root_container_layout, Layout::Tiles);

    let bad = parse_config(
        r#"
        config-version = 2
        after-login-command = ['workspace 1']
        non-empty-workspaces-root-containers-layout-on-startup = 'foo'
        indent-for-nested-containers-with-the-same-orientation = 10
        "#,
    );
    assert_eq!(bad.errors.len(), 3, "errors: {:?}", bad.errors);
}

#[test]
fn split_forbidden_when_flatten_enabled() {
    let bad = parse_config(
        r#"
        config-version = 2
        enable-normalization-flatten-containers = true
        [mode.main.binding]
        alt-h = 'split horizontal'
        "#,
    );
    assert_eq!(bad.errors.len(), 1, "errors: {:?}", bad.errors);

    let ok = parse_config(
        r#"
        config-version = 2
        enable-normalization-flatten-containers = false
        [mode.main.binding]
        alt-h = 'split horizontal'
        "#,
    );
    assert!(ok.errors.is_empty(), "errors: {:?}", ok.errors);
}

#[test]
fn per_monitor_gaps_parsing_and_resolution() {
    let res = parse_config(
        r#"
        config-version = 2
        gaps.outer.top = [{ monitor.main = 16 }, { monitor."dell.*" = 32 }, { monitor.2 = 12 }, 24]
        gaps.inner.horizontal = 8
        "#,
    );
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert!(matches!(
        res.config.gaps.outer.top,
        DynamicConfigValue::PerMonitor { default: 24, .. }
    ));

    let m1 = MonitorInfo {
        id: 1,
        name: "LG UltraFine".into(),
        rect: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        visible_rect: Rect::new(0.0, 0.0, 1920.0, 1040.0),
        is_main: true,
    };
    let m2 = MonitorInfo {
        id: 2,
        name: "DELL U2720Q".into(),
        rect: Rect::new(1920.0, 0.0, 2560.0, 1440.0),
        visible_rect: Rect::new(1920.0, 0.0, 2560.0, 1400.0),
        is_main: false,
    };
    let m3 = MonitorInfo {
        id: 3,
        name: "Built-in Display".into(),
        rect: Rect::new(4480.0, 0.0, 1440.0, 900.0),
        visible_rect: Rect::new(4480.0, 0.0, 1440.0, 860.0),
        is_main: false,
    };
    let all = vec![m1.clone(), m2.clone(), m3.clone()];

    assert_eq!(res.config.gaps.resolve_for(&m1, &all).outer_top, 16);
    assert_eq!(res.config.gaps.resolve_for(&m2, &all).outer_top, 32);
    assert_eq!(res.config.gaps.resolve_for(&m3, &all).outer_top, 24);
    assert_eq!(res.config.gaps.resolve_for(&m3, &all).inner_horizontal, 8);
}

#[test]
fn key_mapping_presets_and_custom_notations() {
    let res = parse_config(
        r#"
        config-version = 2
        [key-mapping]
        preset = 'dvorak'
        [key-mapping.key-notation-to-key-code]
        unicorn = 'u'

        [mode.main.binding]
        alt-unicorn = 'workspace wonderland'
        alt-h = 'focus left'
        "#,
    );
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert_eq!(res.config.key_mapping.preset, KeyMappingPreset::Dvorak);
    let main = &res.config.modes["main"];
    // Custom notation 'unicorn' maps to physical 'u'.
    assert!(main.bindings.contains_key("alt-u"));
    // In Dvorak, 'h' maps to physical 'j'.
    assert_eq!(main.bindings["alt-j"].hotkey.key_code, KeyCode::J);
    assert_eq!(main.bindings["alt-j"].description_with_key_notation, "alt-h");

    // Duplicate physical binding detection.
    let dup = parse_config(
        r#"
        config-version = 2
        [mode.main.binding]
        alt-shift-h = 'move left'
        shift-alt-h = 'move right'
        "#,
    );
    assert!(dup.errors.iter().any(|e| e.contains("Binding redeclaration")));
}

#[test]
fn exec_env_vars_interpolation_and_cycles() {
    let mut base = IndexMap::new();
    base.insert("PATH".to_string(), "/usr/bin".to_string());
    base.insert("HOME".to_string(), "C:\\Users\\test".to_string());
    base.insert("FOO".to_string(), "1".to_string());
    base.insert("BAR".to_string(), "2".to_string());

    let ok = parse_config_with_env(
        r#"
        config-version = 2
        [exec]
        inherit-env-vars = true
        [exec.env-vars]
        PATH = 'C:\tools;${PATH}'
        LITERAL = '$HOME $$HOME $${HOME}'
        "#,
        &base,
    );
    assert!(ok.errors.is_empty(), "errors: {:?}", ok.errors);
    assert_eq!(ok.config.exec_config.env_variables["PATH"], "C:\\tools;/usr/bin");
    assert_eq!(ok.config.exec_config.env_variables["LITERAL"], "$HOME $$HOME $C:\\Users\\test");

    let bad = parse_config_with_env(
        r#"
        config-version = 2
        [exec.env-vars]
        PWD = 'C:\nope'
        FOO = '${BAR}'
        BAR = '${FOO}'
        "#,
        &base,
    );
    assert_eq!(bad.errors.len(), 3, "errors: {:?}", bad.errors);
}

#[test]
fn on_window_detected_table_and_command_if() {
    let res = parse_config(
        r#"
        config-version = 2
        [[on-window-detected]]
        if.app-id = 'code'
        if.window-title-regex-substring = 'settings'
        run = ['layout floating', 'move-node-to-workspace 2']

        [[on-window-detected]]
        if = 'test %{app-name} ~= firefox && test-not %{window-title} = Private'
        run = 'move-node-to-workspace B'

        [[on-window-detected]]
        check-further-callbacks = true
        run = ''
        "#,
    );
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert_eq!(res.config.on_window_detected.len(), 3);
    assert!(matches!(
        res.config.on_window_detected[0].condition,
        OnWindowDetectedCondition::LegacyTable(_)
    ));
    assert!(matches!(
        res.config.on_window_detected[1].condition,
        OnWindowDetectedCondition::Command(_)
    ));

    let bad = parse_config(
        r#"
        config-version = 2
        on-window-detected = [{}]
        "#,
    );
    assert_eq!(bad.errors.len(), 3, "errors: {:?}", bad.errors);
}

#[test]
fn unsupported_toml_types_rejected() {
    let res = parse_config(
        r#"
        config-version = 2
        accordion-padding = 1.5
        "#,
    );
    assert!(res.errors.iter().any(|e| e.contains("Unsupported TOML type: float")));
}

#[test]
fn shell_precedence_and_logical_sort_and_workspace_validation() {
    let expr = parse_shell_expr(
        "list-windows --all | workspace --stdin next && mode main || true; false",
        true,
        false,
    );
    assert!(expr.is_ok(), "shell parse failed: {:?}", expr);

    assert_eq!(compare_logical("2", "10"), Ordering::Less);
    assert_eq!(compare_logical("10", "A"), Ordering::Less);
    assert!(WorkspaceName::parse("1").is_ok());
    assert!(WorkspaceName::parse("focused").is_err());
    assert!(WorkspaceName::parse("-bad").is_err());

    let cmd = parse_cmd_args(
        &["resize".into(), "smart".into(), "-50".into()],
        ParseOptions::default(),
    );
    assert!(matches!(cmd, Ok(CmdArgs::Resize { .. })));

    let mon_assign = parse_config(
        r#"
        config-version = 2
        [workspace-to-monitor-force-assignment]
        7 = ['2', 'main', 'dell']
        "#,
    );
    assert!(mon_assign.errors.is_empty(), "errors: {:?}", mon_assign.errors);
    assert_eq!(
        mon_assign.config.workspace_to_monitor_force_assignment["7"][0],
        MonitorDescription::SequenceNumber(2)
    );
}

#[test]
fn focused_border_config_defaults_and_validation() {
    let def = parse_config("config-version = 2");
    assert!(def.errors.is_empty());
    assert!(!def.config.lock_mouse_to_monitor);
    assert!(def.config.workspace_bar.enabled);
    assert!(def.config.focused_border.enabled);
    assert_eq!(def.config.focused_border.color, 0x7C8FA6);
    assert_eq!(def.config.focused_border.width, 3);
    assert_eq!(def.config.focused_border.radius, 8);
    assert!(def.config.cursor_trail.enabled);
    assert_eq!(def.config.cursor_trail.color, 0x8FA6C2);
    assert_eq!(def.config.cursor_trail.decay_fast_ms, 60);
    assert_eq!(def.config.cursor_trail.decay_slow_ms, 240);

    let custom = parse_config(
        r#"
        config-version = 2
        [focused-border]
        enabled = true
        color = '#ff5500'
        unfocused-color = '#2a3038'
        width = 4
        radius = 10
        show-in-fullscreen = true

        [cursor-trail]
        enabled = true
        color = '#8899aa'
        decay-fast-ms = 100
        decay-slow-ms = 400
        size = 20
        opacity = 160
        "#,
    );
    assert!(custom.errors.is_empty(), "errors: {:?}", custom.errors);
    assert_eq!(custom.config.focused_border.color, 0xFF5500);
    assert_eq!(custom.config.focused_border.unfocused_color, 0x2A3038);
    assert_eq!(custom.config.focused_border.width, 4);
    assert_eq!(custom.config.focused_border.radius, 10);
    assert!(custom.config.focused_border.show_in_fullscreen);
    assert_eq!(custom.config.cursor_trail.color, 0x8899AA);
    assert_eq!(custom.config.cursor_trail.decay_fast_ms, 100);
    assert_eq!(custom.config.cursor_trail.decay_slow_ms, 400);
    assert_eq!(custom.config.cursor_trail.size, 20);
    assert_eq!(custom.config.cursor_trail.opacity, 160);

    let bad = parse_config(
        r#"
        config-version = 2
        [focused-border]
        color = 'not-a-color'
        width = 0
        [cursor-trail]
        decay-fast-ms = 2
        "#,
    );
    assert_eq!(bad.errors.len(), 3, "errors: {:?}", bad.errors);
}

#[test]
fn niri_config_and_layout_commands_parse_cleanly() {
    let custom = parse_config(
        r#"
        config-version = 2
        default-root-container-layout = 'niri'

        [niri]
        default-column-width = 0.6
        preset-column-widths = [0.333, 0.5, 0.667, 1.0]
        center-focused-column = 'always'
        animation-duration-ms = 160
        "#,
    );
    assert!(custom.errors.is_empty(), "errors: {:?}", custom.errors);
    assert_eq!(
        custom.config.default_root_container_layout,
        aerospace_core::model::Layout::Niri
    );
    assert_eq!(custom.config.niri.default_column_width_permille, 600);
    assert_eq!(
        custom.config.niri.preset_column_widths_permille,
        vec![333, 500, 667, 1000]
    );
    assert_eq!(
        custom.config.niri.center_focused_column,
        aerospace_core::config::NiriCenterFocused::Always
    );
    assert_eq!(custom.config.niri.animation_duration_ms, 160);

    let layout_cmd = parse_cmd_args(
        &["layout".into(), "niri".into(), "tiles".into()],
        ParseOptions::default(),
    );
    assert!(layout_cmd.is_ok(), "layout niri parse failed: {:?}", layout_cmd);

    let cycle_cmd = parse_cmd_args(
        &["resize".into(), "width".into(), "cycle".into()],
        ParseOptions::default(),
    );
    assert!(cycle_cmd.is_ok(), "resize width cycle parse failed: {:?}", cycle_cmd);
}
