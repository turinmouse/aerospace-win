use crate::command::{CmdArgs, WorkspaceTarget};
use crate::format::interpolate_env;
use crate::keys::{
    parse_binding_key, KeyCode, KeyMapping, KeyMappingPreset, PhysicalHotkey,
};
use crate::model::{
    CaseInsensitiveRegex, DefaultContainerOrientation, Layout, MonitorDescription, MonitorInfo,
    WorkspaceName,
};
use crate::shell::{parse_shell_expr, parse_shell_seq, ShellExpr};
use indexmap::{IndexMap, IndexSet};
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_TOML: &str = include_str!("default-config.toml");

pub const TOP_LEVEL_KEYS: &[&str] = &[
    "config-version",
    "after-login-command",
    "after-startup-command",
    "on-focus-changed",
    "on-mode-changed",
    "on-focused-monitor-changed",
    "enable-normalization-flatten-containers",
    "enable-normalization-opposite-orientation-for-nested-containers",
    "default-root-container-layout",
    "default-root-container-orientation",
    "experimental-native-tabs",
    "start-at-login",
    "auto-reload-config",
    "automatically-unhide-macos-hidden-apps",
    "accordion-padding",
    "persistent-workspaces",
    "exec-on-workspace-change",
    "exec",
    "key-mapping",
    "mode",
    "gaps",
    "focus-follows-mouse",
    "lock-mouse-to-monitor",
    "focused-border",
    "cursor-trail",
    "workspace-bar",
    "niri",
    "workspace-to-monitor-force-assignment",
    "on-window-detected",
    "non-empty-workspaces-root-containers-layout-on-startup",
    "indent-for-nested-containers-with-the-same-orientation",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynamicConfigValue<T> {
    Constant(T),
    PerMonitor {
        rules: Vec<(MonitorDescription, T)>,
        default: T,
    },
}

impl<T: Copy> DynamicConfigValue<T> {
    pub fn resolve(&self, target: &MonitorInfo, sorted_monitors: &[MonitorInfo]) -> T {
        match self {
            DynamicConfigValue::Constant(v) => *v,
            DynamicConfigValue::PerMonitor { rules, default } => {
                for (desc, val) in rules {
                    if let Some(matched) = MonitorInfo::resolve_description(desc, sorted_monitors) {
                        if matched.id == target.id {
                            return *val;
                        }
                    }
                }
                *default
            }
        }
    }
}

impl Default for DynamicConfigValue<i64> {
    fn default() -> Self {
        Self::Constant(0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InnerGaps {
    pub horizontal: DynamicConfigValue<i64>,
    pub vertical: DynamicConfigValue<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OuterGaps {
    pub left: DynamicConfigValue<i64>,
    pub bottom: DynamicConfigValue<i64>,
    pub top: DynamicConfigValue<i64>,
    pub right: DynamicConfigValue<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gaps {
    pub inner: InnerGaps,
    pub outer: OuterGaps,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolvedGaps {
    pub inner_horizontal: i64,
    pub inner_vertical: i64,
    pub outer_left: i64,
    pub outer_bottom: i64,
    pub outer_top: i64,
    pub outer_right: i64,
}

impl Gaps {
    pub fn resolve_for(&self, monitor: &MonitorInfo, sorted_monitors: &[MonitorInfo]) -> ResolvedGaps {
        ResolvedGaps {
            inner_horizontal: self.inner.horizontal.resolve(monitor, sorted_monitors),
            inner_vertical: self.inner.vertical.resolve(monitor, sorted_monitors),
            outer_left: self.outer.left.resolve(monitor, sorted_monitors),
            outer_bottom: self.outer.bottom.resolve(monitor, sorted_monitors),
            outer_top: self.outer.top.resolve(monitor, sorted_monitors),
            outer_right: self.outer.right.resolve(monitor, sorted_monitors),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub hotkey: PhysicalHotkey,
    pub description_with_key_notation: String,
    pub description_with_key_code: String,
    pub commands: ShellExpr,
    pub raw_commands: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    /// Keyed by canonical `description_with_key_code` (physical key).
    pub bindings: IndexMap<String, HotkeyBinding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowDetectedMatcher {
    pub app_id: Option<String>,
    pub app_name_regex_substring: Option<CaseInsensitiveRegex>,
    pub window_title_regex_substring: Option<CaseInsensitiveRegex>,
    pub workspace: Option<String>,
    pub during_aerospace_startup: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnWindowDetectedCondition {
    LegacyTable(WindowDetectedMatcher),
    Command(ShellExpr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnWindowDetectedCallback {
    pub condition: OnWindowDetectedCondition,
    pub check_further_callbacks: bool,
    pub run: ShellExpr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecConfig {
    pub inherit_env_vars: bool,
    pub env_variables: IndexMap<String, String>,
}

impl ExecConfig {
    pub fn default_from_env(base_env: &IndexMap<String, String>) -> Self {
        Self {
            inherit_env_vars: true,
            env_variables: base_env.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusedBorderConfig {
    pub enabled: bool,
    /// Focused window border RGB color as 0x00RRGGBB.
    pub color: u32,
    /// Unfocused window border RGB color as 0x00RRGGBB.
    pub unfocused_color: u32,
    pub width: u32,
    pub radius: u32,
    pub show_in_fullscreen: bool,
}

impl Default for FocusedBorderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            color: 0x7C8FA6,
            unfocused_color: 0x3E4652,
            width: 3,
            radius: 8,
            show_in_fullscreen: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorTrailConfig {
    pub enabled: bool,
    /// RGB color as 0x00RRGGBB.
    pub color: u32,
    /// Kitty `cursor_trail_decay` fast time in milliseconds (time to reach 1/1024 distance).
    pub decay_fast_ms: u32,
    /// Kitty `cursor_trail_decay` slow time in milliseconds (time to reach 1/1024 distance).
    pub decay_slow_ms: u32,
    /// Base cursor block size in logical DIPs (96 DPI baseline).
    pub size: u32,
    pub opacity: u8,
}

impl Default for CursorTrailConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            color: 0x8FA6C2,
            decay_fast_ms: 60,
            decay_slow_ms: 240,
            size: 16,
            opacity: 205,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceBarPosition {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBarConfig {
    pub enabled: bool,
    pub position: WorkspaceBarPosition,
    pub offset_x: i32,
    pub show_empty: bool,
}

impl Default for WorkspaceBarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: WorkspaceBarPosition::Left,
            offset_x: 8,
            show_empty: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NiriCenterFocused {
    Never,
    OnOverflow,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NiriConfig {
    /// Default column width in permille of viewport (500 = 50%, range 150..=1000).
    pub default_column_width_permille: u32,
    /// Preset column widths in permille cycled by `resize smart cycle` / `resize width cycle`.
    pub preset_column_widths_permille: Vec<u32>,
    /// Viewport centering policy when focusing columns.
    pub center_focused_column: NiriCenterFocused,
    /// Smooth horizontal scroll animation duration in milliseconds (0 disables animation).
    pub animation_duration_ms: u32,
}

impl Default for NiriConfig {
    fn default() -> Self {
        Self {
            default_column_width_permille: 500,
            preset_column_widths_permille: vec![333, 500, 667, 1000],
            center_focused_column: NiriCenterFocused::OnOverflow,
            animation_duration_ms: 180,
        }
    }
}

impl NiriConfig {
    pub fn default_column_fraction(&self) -> f64 {
        (self.default_column_width_permille.clamp(150, 1000) as f64) / 1000.0
    }

    pub fn preset_fractions(&self) -> Vec<f64> {
        if self.preset_column_widths_permille.is_empty() {
            vec![1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0]
        } else {
            self.preset_column_widths_permille
                .iter()
                .map(|&p| (p.clamp(150, 1000) as f64) / 1000.0)
                .collect()
        }
    }
}

pub fn parse_hex_color(raw: &str) -> Result<u32, String> {
    let hex = raw
        .strip_prefix('#')
        .or_else(|| raw.strip_prefix("0x"))
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "Invalid hex color '{raw}'. Expected 6-digit hex like '#3b82f6'"
        ));
    }
    u32::from_str_radix(hex, 16).map_err(|e| format!("Invalid hex color '{raw}': {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub config_version: i64,
    pub after_startup_command: ShellExpr,
    pub on_focus_changed: ShellExpr,
    pub on_mode_changed: ShellExpr,
    pub on_focused_monitor_changed: ShellExpr,
    pub enable_normalization_flatten_containers: bool,
    pub enable_normalization_opposite_orientation_for_nested_containers: bool,
    pub default_root_container_layout: Layout,
    pub default_root_container_orientation: DefaultContainerOrientation,
    pub experimental_native_tabs: bool,
    pub start_at_login: bool,
    pub auto_reload_config: bool,
    pub automatically_unhide_macos_hidden_apps: bool,
    pub accordion_padding: i64,
    pub persistent_workspaces: IndexSet<String>,
    pub exec_on_workspace_change: Vec<String>,
    pub exec_config: ExecConfig,
    pub key_mapping: KeyMapping,
    pub modes: IndexMap<String, Mode>,
    pub gaps: Gaps,
    pub focus_follows_mouse_enabled: bool,
    pub lock_mouse_to_monitor: bool,
    pub focused_border: FocusedBorderConfig,
    pub cursor_trail: CursorTrailConfig,
    pub workspace_bar: WorkspaceBarConfig,
    pub niri: NiriConfig,
    pub workspace_to_monitor_force_assignment: IndexMap<String, Vec<MonitorDescription>>,
    pub on_window_detected: Vec<OnWindowDetectedCallback>,
}

impl Config {
    pub fn struct_default(base_env: &IndexMap<String, String>) -> Self {
        Self {
            config_version: 1,
            after_startup_command: ShellExpr::Empty,
            on_focus_changed: ShellExpr::Empty,
            on_mode_changed: ShellExpr::Empty,
            on_focused_monitor_changed: ShellExpr::Empty,
            enable_normalization_flatten_containers: true,
            enable_normalization_opposite_orientation_for_nested_containers: true,
            default_root_container_layout: Layout::Tiles,
            default_root_container_orientation: DefaultContainerOrientation::Auto,
            experimental_native_tabs: false,
            start_at_login: false,
            auto_reload_config: false,
            automatically_unhide_macos_hidden_apps: false,
            accordion_padding: 30,
            persistent_workspaces: IndexSet::new(),
            exec_on_workspace_change: Vec::new(),
            exec_config: ExecConfig::default_from_env(base_env),
            key_mapping: KeyMapping::default(),
            modes: IndexMap::new(),
            gaps: Gaps::default(),
            focus_follows_mouse_enabled: false,
            lock_mouse_to_monitor: false,
            focused_border: FocusedBorderConfig::default(),
            cursor_trail: CursorTrailConfig::default(),
            workspace_bar: WorkspaceBarConfig::default(),
            niri: NiriConfig::default(),
            workspace_to_monitor_force_assignment: IndexMap::new(),
            on_window_detected: Vec::new(),
        }
    }

    pub fn bundled_default() -> Self {
        let base_env = current_process_env();
        let parsed = parse_config_with_env(DEFAULT_CONFIG_TOML, &base_env);
        debug_assert!(
            parsed.errors.is_empty(),
            "Bundled default-config.toml must parse without errors: {:?}",
            parsed.errors
        );
        parsed.config
    }
}

#[derive(Debug, Clone)]
pub struct ParseConfigResult {
    pub config: Config,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub prevent_config_reload: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveredConfig {
    Explicit(PathBuf),
    UserFile(PathBuf),
    BundledDefault,
    Ambiguous(Vec<PathBuf>),
}

pub fn discover_config_path(explicit: Option<&Path>) -> DiscoveredConfig {
    if let Some(p) = explicit {
        return DiscoveredConfig::Explicit(p.to_path_buf());
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let Some(home) = home else {
        return DiscoveredConfig::BundledDefault;
    };
    let dotfile = home.join(".aerospace.toml");
    let xdg_base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let xdg_file = xdg_base.join("aerospace").join("aerospace.toml");

    let mut found = Vec::new();
    if dotfile.exists() {
        found.push(dotfile);
    }
    if xdg_file.exists() && !found.iter().any(|p| p == &xdg_file) {
        found.push(xdg_file);
    }

    match found.len() {
        0 => DiscoveredConfig::BundledDefault,
        1 => DiscoveredConfig::UserFile(found.into_iter().next().unwrap()),
        _ => DiscoveredConfig::Ambiguous(found),
    }
}

pub fn current_process_env() -> IndexMap<String, String> {
    std::env::vars().collect()
}

pub fn parse_config(toml_str: &str) -> ParseConfigResult {
    parse_config_with_env(toml_str, &current_process_env())
}

pub fn parse_config_with_env(toml_str: &str, base_env: &IndexMap<String, String>) -> ParseConfigResult {
    let mut config = Config::struct_default(base_env);
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let raw_val: toml::Value = match toml::from_str(toml_str) {
        Ok(v) => v,
        Err(e) => {
            return ParseConfigResult {
                config,
                errors: vec![format!("TOML syntax error: {e}")],
                warnings,
                prevent_config_reload: true,
            };
        }
    };

    let Some(root_table) = raw_val.as_table() else {
        return ParseConfigResult {
            config,
            errors: vec!["TOML root must be a table".to_string()],
            warnings,
            prevent_config_reload: true,
        };
    };

    // Validate no unsupported TOML types (Float / Datetime) exist anywhere.
    check_supported_toml_types(&raw_val, "", &mut errors);

    // 1. Parse `config-version` first.
    if let Some(val) = root_table.get("config-version") {
        match val.as_integer() {
            Some(v) if (1..=2).contains(&v) => config.config_version = v,
            Some(v) => errors.push(format!(
                "config-version: Expected integer in range 1..=2, got {v}"
            )),
            None => errors.push(format!(
                "config-version: Expected type is 'integer', but actual type is '{}'",
                toml_type_name(val)
            )),
        }
    }
    if config.config_version < 2 {
        warnings.push(
            "The current 'config-version = 1' is outdated. Please consider migrating to 'config-version = 2'"
                .to_string(),
        );
    }

    // 2. Parse `key-mapping` before `mode`.
    if let Some(val) = root_table.get("key-mapping") {
        if let Some(km) = parse_key_mapping(val, "key-mapping", &mut errors) {
            config.key_mapping = km;
        }
    }
    let resolved_key_map = config.key_mapping.resolve();

    // 3. Parse all other top-level keys in declaration order.
    let mut explicit_persistent_workspaces = false;
    for (key, val) in root_table {
        match key.as_str() {
            "config-version" | "key-mapping" => {}
            "after-login-command" => match val.as_array() {
                Some(arr) if arr.is_empty() => {}
                Some(_) => errors.push(
                    "after-login-command: Deprecated since 0.19.0. Remove non-empty entries or drop the key"
                        .to_string(),
                ),
                None => errors.push(format!(
                    "after-login-command: Expected type is 'array', but actual type is '{}'",
                    toml_type_name(val)
                )),
            },
            "after-startup-command" => {
                if let Some(expr) = parse_config_shell_value(val, "after-startup-command", true, &mut errors) {
                    config.after_startup_command = expr;
                }
            }
            "on-focus-changed" => {
                if let Some(expr) = parse_config_shell_value(val, "on-focus-changed", true, &mut errors) {
                    config.on_focus_changed = expr;
                }
            }
            "on-mode-changed" => {
                if let Some(expr) = parse_config_shell_value(val, "on-mode-changed", true, &mut errors) {
                    config.on_mode_changed = expr;
                }
            }
            "on-focused-monitor-changed" => {
                if let Some(expr) =
                    parse_config_shell_value(val, "on-focused-monitor-changed", true, &mut errors)
                {
                    config.on_focused_monitor_changed = expr;
                }
            }
            "lock-mouse-to-monitor" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.lock_mouse_to_monitor = b;
                }
            }
            "enable-normalization-flatten-containers" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.enable_normalization_flatten_containers = b;
                }
            }
            "enable-normalization-opposite-orientation-for-nested-containers" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.enable_normalization_opposite_orientation_for_nested_containers = b;
                }
            }
            "default-root-container-layout" => {
                if let Some(s) = expect_string(val, key, &mut errors) {
                    match s {
                        "tiles" | "list" => config.default_root_container_layout = Layout::Tiles,
                        "accordion" => config.default_root_container_layout = Layout::Accordion,
                        "niri" | "scrolling" => config.default_root_container_layout = Layout::Niri,
                        other => errors.push(format!(
                            "{key}: Can't parse '{other}'. Possible values: (tiles|accordion|niri)"
                        )),
                    }
                }
            }
            "default-root-container-orientation" => {
                if let Some(s) = expect_string(val, key, &mut errors) {
                    match s {
                        "horizontal" => {
                            config.default_root_container_orientation = DefaultContainerOrientation::Horizontal
                        }
                        "vertical" => {
                            config.default_root_container_orientation = DefaultContainerOrientation::Vertical
                        }
                        "auto" => {
                            config.default_root_container_orientation = DefaultContainerOrientation::Auto
                        }
                        other => errors.push(format!(
                            "{key}: Can't parse '{other}'. Possible values: (horizontal|vertical|auto)"
                        )),
                    }
                }
            }
            "experimental-native-tabs" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.experimental_native_tabs = b;
                }
            }
            "start-at-login" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.start_at_login = b;
                }
            }
            "auto-reload-config" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.auto_reload_config = b;
                }
            }
            "automatically-unhide-macos-hidden-apps" => {
                if let Some(b) = expect_bool(val, key, &mut errors) {
                    config.automatically_unhide_macos_hidden_apps = b;
                }
            }
            "accordion-padding" => {
                if let Some(i) = expect_int(val, key, &mut errors) {
                    config.accordion_padding = i;
                }
            }
            "persistent-workspaces" => {
                explicit_persistent_workspaces = true;
                if config.config_version < 2 {
                    errors.push(
                        "persistent-workspaces: This config option is only available since 'config-version = 2'"
                            .to_string(),
                    );
                } else if let Some(arr) = expect_array(val, key, &mut errors) {
                    let mut set = IndexSet::new();
                    for (idx, item) in arr.iter().enumerate() {
                        if let Some(s) = expect_string(item, &format!("{key}[{idx}]"), &mut errors) {
                            if !set.insert(s.to_string()) {
                                errors.push(format!(
                                    "{key}[{idx}]: Duplicate persistent workspace '{s}'"
                                ));
                            }
                        }
                    }
                    config.persistent_workspaces = set;
                }
            }
            "exec-on-workspace-change" => {
                if let Some(arr) = expect_array(val, key, &mut errors) {
                    let mut out = Vec::with_capacity(arr.len());
                    for (idx, item) in arr.iter().enumerate() {
                        if let Some(s) = expect_string(item, &format!("{key}[{idx}]"), &mut errors) {
                            out.push(s.to_string());
                        }
                    }
                    config.exec_on_workspace_change = out;
                }
            }
            "exec" => {
                if let Some(exec_cfg) = parse_exec_config(val, base_env, &mut errors) {
                    config.exec_config = exec_cfg;
                }
            }
            "mode" => {
                config.modes = parse_modes(val, &resolved_key_map, &mut errors);
            }
            "gaps" => {
                config.gaps = parse_gaps(val, &mut errors);
            }
            "focus-follows-mouse" => {
                if let Some(enabled) = parse_focus_follows_mouse(val, &mut errors) {
                    config.focus_follows_mouse_enabled = enabled;
                }
            }
            "focused-border" => {
                if let Some(border) = parse_focused_border(val, &mut errors) {
                    config.focused_border = border;
                }
            }
            "cursor-trail" => {
                if let Some(trail) = parse_cursor_trail(val, &mut errors) {
                    config.cursor_trail = trail;
                }
            }
            "workspace-bar" => {
                if let Some(bar) = parse_workspace_bar(val, &mut errors) {
                    config.workspace_bar = bar;
                }
            }
            "niri" => {
                if let Some(niri) = parse_niri_config(val, &mut errors) {
                    config.niri = niri;
                }
            }
            "workspace-to-monitor-force-assignment" => {
                config.workspace_to_monitor_force_assignment =
                    parse_workspace_to_monitor_assignment(val, &mut errors);
            }
            "on-window-detected" => {
                config.on_window_detected = parse_on_window_detected(val, &mut errors);
            }
            "non-empty-workspaces-root-containers-layout-on-startup" => {
                if let Some(s) = expect_string(val, key, &mut errors) {
                    if s != "smart" {
                        errors.push(format!(
                            "{key}: Deprecated option only accepts 'smart', got '{s}'"
                        ));
                    }
                }
            }
            "indent-for-nested-containers-with-the-same-orientation" => {
                errors.push(format!("{key}: Deprecated. Please drop it from the config."));
            }
            unknown => {
                errors.push(format!("{unknown}: Unknown top-level key"));
            }
        }
    }

    // 4. Cross-checks after parsing all keys.
    if config.enable_normalization_flatten_containers {
        for (mode_name, mode) in &config.modes {
            for (binding_key, binding) in &mode.bindings {
                let mut uses_split = false;
                binding.commands.visit_commands(&mut |cmd| {
                    if matches!(cmd, CmdArgs::Split { .. }) {
                        uses_split = true;
                    }
                });
                if uses_split {
                    errors.push(format!(
                        "mode.{mode_name}.binding.{binding_key}: 'split' command is incompatible with 'enable-normalization-flatten-containers = true'"
                    ));
                }
            }
        }
    }

    // 5. In config-version = 1, derive `persistent-workspaces` from mode bindings and force assignments.
    if config.config_version == 1 && !explicit_persistent_workspaces {
        let mut derived = IndexSet::new();
        for mode in config.modes.values() {
            for binding in mode.bindings.values() {
                binding.commands.visit_commands(&mut |cmd| match cmd {
                    CmdArgs::Workspace {
                        target: WorkspaceTarget::Direct(ws),
                        ..
                    }
                    | CmdArgs::MoveNodeToWorkspace {
                        target: WorkspaceTarget::Direct(ws),
                        ..
                    } => {
                        derived.insert(ws.as_str().to_string());
                    }
                    _ => {}
                });
            }
        }
        for ws in config.workspace_to_monitor_force_assignment.keys() {
            derived.insert(ws.clone());
        }
        config.persistent_workspaces = derived;
    }

    ParseConfigResult {
        config,
        errors,
        warnings,
        prevent_config_reload: false,
    }
}

fn check_supported_toml_types(val: &toml::Value, path: &str, errors: &mut Vec<String>) {
    match val {
        toml::Value::Float(_) => {
            if !path.starts_with("niri.") {
                errors.push(format!("{path}: Unsupported TOML type: float"));
            }
        }
        toml::Value::Datetime(_) => {
            errors.push(format!("{path}: Unsupported TOML type: datetime"));
        }
        toml::Value::Array(arr) => {
            for (i, item) in arr.iter().enumerate() {
                let child = if path.is_empty() {
                    format!("[{i}]")
                } else {
                    format!("{path}[{i}]")
                };
                check_supported_toml_types(item, &child, errors);
            }
        }
        toml::Value::Table(tbl) => {
            for (k, v) in tbl {
                let child = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                check_supported_toml_types(v, &child, errors);
            }
        }
        toml::Value::String(_) | toml::Value::Integer(_) | toml::Value::Boolean(_) => {}
    }
}

fn toml_type_name(val: &toml::Value) -> &'static str {
    match val {
        toml::Value::String(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "table",
    }
}

fn expect_bool(val: &toml::Value, path: &str, errors: &mut Vec<String>) -> Option<bool> {
    match val.as_bool() {
        Some(b) => Some(b),
        None => {
            errors.push(format!(
                "{path}: Expected type is 'boolean', but actual type is '{}'",
                toml_type_name(val)
            ));
            None
        }
    }
}

fn expect_int(val: &toml::Value, path: &str, errors: &mut Vec<String>) -> Option<i64> {
    match val.as_integer() {
        Some(i) => Some(i),
        None => {
            errors.push(format!(
                "{path}: Expected type is 'integer', but actual type is '{}'",
                toml_type_name(val)
            ));
            None
        }
    }
}

fn expect_string<'a>(val: &'a toml::Value, path: &str, errors: &mut Vec<String>) -> Option<&'a str> {
    match val.as_str() {
        Some(s) => Some(s),
        None => {
            errors.push(format!(
                "{path}: Expected type is 'string', but actual type is '{}'",
                toml_type_name(val)
            ));
            None
        }
    }
}

fn expect_array<'a>(
    val: &'a toml::Value,
    path: &str,
    errors: &mut Vec<String>,
) -> Option<&'a Vec<toml::Value>> {
    match val.as_array() {
        Some(a) => Some(a),
        None => {
            errors.push(format!(
                "{path}: Expected type is 'array', but actual type is '{}'",
                toml_type_name(val)
            ));
            None
        }
    }
}

fn expect_non_empty_table<'a>(
    val: &'a toml::Value,
    path: &str,
    errors: &mut Vec<String>,
) -> Option<&'a toml::map::Map<String, toml::Value>> {
    match val.as_table() {
        Some(t) if t.is_empty() => {
            errors.push(format!("{path}: Empty table is not allowed here"));
            None
        }
        Some(t) => Some(t),
        None => {
            errors.push(format!(
                "{path}: Expected type is 'table', but actual type is '{}'",
                toml_type_name(val)
            ));
            None
        }
    }
}

fn parse_config_shell_value(
    val: &toml::Value,
    path: &str,
    allow_exec_and_forget: bool,
    errors: &mut Vec<String>,
) -> Option<ShellExpr> {
    match val {
        toml::Value::String(s) => match parse_shell_expr(s, allow_exec_and_forget, false) {
            Ok(expr) => Some(expr),
            Err(e) => {
                errors.push(format!("{path}: {e}"));
                None
            }
        },
        toml::Value::Array(arr) => {
            let mut raws = Vec::with_capacity(arr.len());
            let mut ok = true;
            for (i, item) in arr.iter().enumerate() {
                if let Some(s) = expect_string(item, &format!("{path}[{i}]"), errors) {
                    raws.push(s.to_string());
                } else {
                    ok = false;
                }
            }
            if !ok {
                return None;
            }
            match parse_shell_seq(&raws, allow_exec_and_forget, false) {
                Ok(expr) => Some(expr),
                Err(e) => {
                    errors.push(format!("{path}: {e}"));
                    None
                }
            }
        }
        other => {
            errors.push(format!(
                "{path}: Expected type is 'string' or 'array of strings', but actual type is '{}'",
                toml_type_name(other)
            ));
            None
        }
    }
}

fn parse_key_mapping(
    val: &toml::Value,
    path: &str,
    errors: &mut Vec<String>,
) -> Option<KeyMapping> {
    let table = expect_non_empty_table(val, path, errors)?;
    let mut km = KeyMapping::default();
    for (k, v) in table {
        let child_path = format!("{path}.{k}");
        match k.as_str() {
            "preset" => {
                if let Some(s) = expect_string(v, &child_path, errors) {
                    match KeyMappingPreset::parse(s) {
                        Some(p) => km.preset = p,
                        None => errors.push(format!(
                            "{child_path}: Can't parse '{s}'. Possible values: (qwerty|dvorak|colemak)"
                        )),
                    }
                }
            }
            "key-notation-to-key-code" => match v.as_table() {
                Some(map_tbl) => {
                    for (notation, code_val) in map_tbl {
                        let entry_path = format!("{child_path}.{notation}");
                        if notation.is_empty()
                            || notation.contains('-')
                            || notation.chars().any(|c| c.is_whitespace())
                        {
                            errors.push(format!(
                                "{entry_path}: Invalid key notation '{notation}'. Whitespace and '-' are disallowed"
                            ));
                            continue;
                        }
                        if let Some(code_str) = expect_string(code_val, &entry_path, errors) {
                            match KeyCode::parse_qwerty(code_str) {
                                Some(kc) => {
                                    km.key_notation_to_key_code.insert(notation.clone(), kc);
                                }
                                None => errors.push(format!(
                                    "{entry_path}: Unknown physical key code '{code_str}'"
                                )),
                            }
                        }
                    }
                }
                None => errors.push(format!(
                    "{child_path}: Expected type is 'table', but actual type is '{}'",
                    toml_type_name(v)
                )),
            },
            unknown => errors.push(format!("{path}.{unknown}: Unknown key")),
        }
    }
    Some(km)
}

fn parse_modes(
    val: &toml::Value,
    resolved_key_map: &IndexMap<String, KeyCode>,
    errors: &mut Vec<String>,
) -> IndexMap<String, Mode> {
    let mut modes = IndexMap::new();
    let Some(table) = val.as_table() else {
        errors.push(format!(
            "mode: Expected type is 'table', but actual type is '{}'",
            toml_type_name(val)
        ));
        return modes;
    };

    if !table.contains_key("main") {
        errors.push("mode: Please specify 'main' mode".to_string());
    }

    for (mode_name, mode_val) in table {
        let mode_path = format!("mode.{mode_name}");
        let Some(mode_tbl) = mode_val.as_table() else {
            errors.push(format!(
                "{mode_path}: Expected type is 'table', but actual type is '{}'",
                toml_type_name(mode_val)
            ));
            continue;
        };
        if mode_tbl.is_empty() {
            errors.push(format!(
                "{mode_path}: Empty table is not allowed here. Please use 'mode.{mode_name}.binding = {{}}' instead"
            ));
            continue;
        }
        let mut mode = Mode {
            name: mode_name.clone(),
            bindings: IndexMap::new(),
        };
        for (sub_k, sub_v) in mode_tbl {
            if sub_k != "binding" {
                errors.push(format!("{mode_path}.{sub_k}: Unknown key"));
                continue;
            }
            let binding_path = format!("{mode_path}.binding");
            let Some(binding_tbl) = sub_v.as_table() else {
                errors.push(format!(
                    "{binding_path}: Expected type is 'table', but actual type is '{}'",
                    toml_type_name(sub_v)
                ));
                continue;
            };
            for (raw_key, cmd_val) in binding_tbl {
                let entry_path = format!("{binding_path}.{raw_key}");
                let (hotkey, desc_notation) = match parse_binding_key(raw_key, resolved_key_map) {
                    Ok(pair) => pair,
                    Err(e) => {
                        errors.push(format!("{entry_path}: {e}"));
                        continue;
                    }
                };
                let desc_code = hotkey.description_with_key_code();
                if mode.bindings.contains_key(&desc_code) {
                    errors.push(format!("{entry_path}: '{desc_code}' Binding redeclaration"));
                }
                let raw_commands = match cmd_val {
                    toml::Value::String(s) => vec![s.clone()],
                    toml::Value::Array(arr) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    _ => Vec::new(),
                };
                if let Some(commands) = parse_config_shell_value(cmd_val, &entry_path, true, errors) {
                    mode.bindings.insert(
                        desc_code.clone(),
                        HotkeyBinding {
                            hotkey,
                            description_with_key_notation: desc_notation,
                            description_with_key_code: desc_code,
                            commands,
                            raw_commands,
                        },
                    );
                }
            }
        }
        modes.insert(mode_name.clone(), mode);
    }

    modes
}

fn parse_gaps(val: &toml::Value, errors: &mut Vec<String>) -> Gaps {
    let mut gaps = Gaps::default();
    let Some(table) = expect_non_empty_table(val, "gaps", errors) else {
        return gaps;
    };
    for (k, v) in table {
        match k.as_str() {
            "inner" => {
                if let Some(inner_tbl) = expect_non_empty_table(v, "gaps.inner", errors) {
                    for (ik, iv) in inner_tbl {
                        let path = format!("gaps.inner.{ik}");
                        match ik.as_str() {
                            "horizontal" => {
                                if let Some(d) = parse_dynamic_int(iv, &path, errors) {
                                    gaps.inner.horizontal = d;
                                }
                            }
                            "vertical" => {
                                if let Some(d) = parse_dynamic_int(iv, &path, errors) {
                                    gaps.inner.vertical = d;
                                }
                            }
                            unknown => errors.push(format!("gaps.inner.{unknown}: Unknown key")),
                        }
                    }
                }
            }
            "outer" => {
                if let Some(outer_tbl) = expect_non_empty_table(v, "gaps.outer", errors) {
                    for (ok, ov) in outer_tbl {
                        let path = format!("gaps.outer.{ok}");
                        match ok.as_str() {
                            "left" => {
                                if let Some(d) = parse_dynamic_int(ov, &path, errors) {
                                    gaps.outer.left = d;
                                }
                            }
                            "bottom" => {
                                if let Some(d) = parse_dynamic_int(ov, &path, errors) {
                                    gaps.outer.bottom = d;
                                }
                            }
                            "top" => {
                                if let Some(d) = parse_dynamic_int(ov, &path, errors) {
                                    gaps.outer.top = d;
                                }
                            }
                            "right" => {
                                if let Some(d) = parse_dynamic_int(ov, &path, errors) {
                                    gaps.outer.right = d;
                                }
                            }
                            unknown => errors.push(format!("gaps.outer.{unknown}: Unknown key")),
                        }
                    }
                }
            }
            unknown => errors.push(format!("gaps.{unknown}: Unknown key")),
        }
    }
    gaps
}

fn parse_dynamic_int(
    val: &toml::Value,
    path: &str,
    errors: &mut Vec<String>,
) -> Option<DynamicConfigValue<i64>> {
    match val {
        toml::Value::Integer(n) => Some(DynamicConfigValue::Constant(*n)),
        toml::Value::Array(arr) => {
            if arr.is_empty() {
                errors.push(format!("{path}: Array must not be empty"));
                return None;
            }
            let last = arr.last().unwrap();
            let Some(default_val) = last.as_integer() else {
                errors.push(format!(
                    "{path}: The last item in the array must be an integer default value, found '{}'",
                    toml_type_name(last)
                ));
                return None;
            };
            if arr.len() < 2 {
                errors.push(format!(
                    "{path}: Per-monitor array must specify at least one monitor rule before the default value"
                ));
                return None;
            }
            let mut rules = Vec::new();
            for (idx, item) in arr[..arr.len() - 1].iter().enumerate() {
                let item_path = format!("{path}[{idx}]");
                let Some(tbl) = item.as_table() else {
                    errors.push(format!(
                        "{item_path}: Expected a table '{{ monitor.<pattern> = <int> }}', found '{}'",
                        toml_type_name(item)
                    ));
                    continue;
                };
                if tbl.len() != 1 || !tbl.contains_key("monitor") {
                    errors.push(format!(
                        "{item_path}: Expected table with a single key 'monitor'"
                    ));
                    continue;
                }
                let mon_val = &tbl["monitor"];
                let Some(mon_tbl) = mon_val.as_table() else {
                    errors.push(format!(
                        "{item_path}.monitor: Expected table with a single monitor pattern key"
                    ));
                    continue;
                };
                if mon_tbl.len() != 1 {
                    errors.push(format!(
                        "{item_path}.monitor: Expected table with a single monitor pattern key"
                    ));
                    continue;
                }
                let (pattern_key, int_val) = mon_tbl.iter().next().unwrap();
                let desc = match MonitorDescription::parse(pattern_key) {
                    Ok(d) => d,
                    Err(e) => {
                        errors.push(format!("{item_path}.monitor.{pattern_key}: {e}"));
                        continue;
                    }
                };
                if let Some(n) = expect_int(int_val, &format!("{item_path}.monitor.{pattern_key}"), errors) {
                    rules.push((desc, n));
                }
            }
            Some(DynamicConfigValue::PerMonitor {
                rules,
                default: default_val,
            })
        }
        other => {
            errors.push(format!(
                "{path}: Expected integer or per-monitor array, found '{}'",
                toml_type_name(other)
            ));
            None
        }
    }
}

fn parse_focus_follows_mouse(val: &toml::Value, errors: &mut Vec<String>) -> Option<bool> {
    let table = expect_non_empty_table(val, "focus-follows-mouse", errors)?;
    let mut enabled = false;
    for (k, v) in table {
        match k.as_str() {
            "enabled" => {
                if let Some(b) = expect_bool(v, "focus-follows-mouse.enabled", errors) {
                    enabled = b;
                }
            }
            unknown => errors.push(format!("focus-follows-mouse.{unknown}: Unknown key")),
        }
    }
    Some(enabled)
}

fn parse_focused_border(
    val: &toml::Value,
    errors: &mut Vec<String>,
) -> Option<FocusedBorderConfig> {
    let table = expect_non_empty_table(val, "focused-border", errors)?;
    let mut cfg = FocusedBorderConfig::default();
    for (k, v) in table {
        let path = format!("focused-border.{k}");
        match k.as_str() {
            "enabled" => {
                if let Some(b) = expect_bool(v, &path, errors) {
                    cfg.enabled = b;
                }
            }
            "color" => {
                if let Some(s) = expect_string(v, &path, errors) {
                    match parse_hex_color(s) {
                        Ok(c) => cfg.color = c,
                        Err(e) => errors.push(format!("{path}: {e}")),
                    }
                }
            }
            "unfocused-color" => {
                if let Some(s) = expect_string(v, &path, errors) {
                    match parse_hex_color(s) {
                        Ok(c) => cfg.unfocused_color = c,
                        Err(e) => errors.push(format!("{path}: {e}")),
                    }
                }
            }
            "width" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (1..=32).contains(&n) {
                        cfg.width = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 1..=32, got {n}"));
                    }
                }
            }
            "radius" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (0..=64).contains(&n) {
                        cfg.radius = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 0..=64, got {n}"));
                    }
                }
            }
            "show-in-fullscreen" => {
                if let Some(b) = expect_bool(v, &path, errors) {
                    cfg.show_in_fullscreen = b;
                }
            }
            unknown => errors.push(format!("focused-border.{unknown}: Unknown key")),
        }
    }
    Some(cfg)
}

fn parse_workspace_bar(
    val: &toml::Value,
    errors: &mut Vec<String>,
) -> Option<WorkspaceBarConfig> {
    let table = expect_non_empty_table(val, "workspace-bar", errors)?;
    let mut cfg = WorkspaceBarConfig::default();
    for (k, v) in table {
        let path = format!("workspace-bar.{k}");
        match k.as_str() {
            "enabled" => {
                if let Some(b) = expect_bool(v, &path, errors) {
                    cfg.enabled = b;
                }
            }
            "position" => {
                if let Some(s) = expect_string(v, &path, errors) {
                    match s {
                        "left" => cfg.position = WorkspaceBarPosition::Left,
                        "right" => cfg.position = WorkspaceBarPosition::Right,
                        other => errors.push(format!(
                            "{path}: Can't parse '{other}'. Possible values: (left|right)"
                        )),
                    }
                }
            }
            "offset-x" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (0..=2000).contains(&n) {
                        cfg.offset_x = n as i32;
                    } else {
                        errors.push(format!("{path}: Must be in range 0..=2000"));
                    }
                }
            }
            "show-empty" => {
                if let Some(b) = expect_bool(v, &path, errors) {
                    cfg.show_empty = b;
                }
            }
            other => errors.push(format!("workspace-bar: Unknown key '{other}'")),
        }
    }
    Some(cfg)
}

fn parse_cursor_trail(
    val: &toml::Value,
    errors: &mut Vec<String>,
) -> Option<CursorTrailConfig> {
    let table = expect_non_empty_table(val, "cursor-trail", errors)?;
    let mut cfg = CursorTrailConfig::default();
    for (k, v) in table {
        let path = format!("cursor-trail.{k}");
        match k.as_str() {
            "enabled" => {
                if let Some(b) = expect_bool(v, &path, errors) {
                    cfg.enabled = b;
                }
            }
            "color" => {
                if let Some(s) = expect_string(v, &path, errors) {
                    match parse_hex_color(s) {
                        Ok(c) => cfg.color = c,
                        Err(e) => errors.push(format!("{path}: {e}")),
                    }
                }
            }
            "decay-fast-ms" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (10..=2000).contains(&n) {
                        cfg.decay_fast_ms = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 10..=2000, got {n}"));
                    }
                }
            }
            "decay-slow-ms" | "duration-ms" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (20..=2000).contains(&n) {
                        cfg.decay_slow_ms = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 20..=2000, got {n}"));
                    }
                }
            }
            "size" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (4..=64).contains(&n) {
                        cfg.size = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 4..=64, got {n}"));
                    }
                }
            }
            "opacity" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (10..=255).contains(&n) {
                        cfg.opacity = n as u8;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 10..=255, got {n}"));
                    }
                }
            }
            unknown => errors.push(format!("cursor-trail.{unknown}: Unknown key")),
        }
    }
    Some(cfg)
}

fn parse_fraction_permille(v: &toml::Value, path: &str, errors: &mut Vec<String>) -> Option<u32> {
    match v {
        toml::Value::Float(f) => {
            if (0.15..=1.0).contains(f) {
                Some((*f * 1000.0).round() as u32)
            } else {
                errors.push(format!("{path}: Expected fraction in range 0.15..=1.0, got {f}"));
                None
            }
        }
        toml::Value::Integer(i) => {
            if *i == 1 {
                Some(1000)
            } else if (15..=100).contains(i) {
                Some((*i as u32) * 10)
            } else {
                errors.push(format!(
                    "{path}: Expected fraction (0.15..=1.0) or percentage (15..=100), got {i}"
                ));
                None
            }
        }
        other => {
            errors.push(format!(
                "{path}: Expected float (0.15..=1.0) or integer percentage (15..=100), got {}",
                other.type_str()
            ));
            None
        }
    }
}

fn parse_niri_config(val: &toml::Value, errors: &mut Vec<String>) -> Option<NiriConfig> {
    let table = expect_non_empty_table(val, "niri", errors)?;
    let mut cfg = NiriConfig::default();
    for (k, v) in table {
        let path = format!("niri.{k}");
        match k.as_str() {
            "default-column-width" => {
                if let Some(p) = parse_fraction_permille(v, &path, errors) {
                    cfg.default_column_width_permille = p;
                }
            }
            "preset-column-widths" => {
                if let Some(arr) = expect_array(v, &path, errors) {
                    let mut list = Vec::with_capacity(arr.len());
                    for (idx, item) in arr.iter().enumerate() {
                        if let Some(p) =
                            parse_fraction_permille(item, &format!("{path}[{idx}]"), errors)
                        {
                            list.push(p);
                        }
                    }
                    if list.is_empty() {
                        errors.push(format!("{path}: Must contain at least one preset width"));
                    } else {
                        cfg.preset_column_widths_permille = list;
                    }
                }
            }
            "center-focused-column" => {
                if let Some(s) = expect_string(v, &path, errors) {
                    match s {
                        "never" => cfg.center_focused_column = NiriCenterFocused::Never,
                        "on-overflow" => cfg.center_focused_column = NiriCenterFocused::OnOverflow,
                        "always" => cfg.center_focused_column = NiriCenterFocused::Always,
                        other => errors.push(format!(
                            "{path}: Can't parse '{other}'. Possible values: (never|on-overflow|always)"
                        )),
                    }
                }
            }
            "animation-duration-ms" => {
                if let Some(n) = expect_int(v, &path, errors) {
                    if (0..=1000).contains(&n) {
                        cfg.animation_duration_ms = n as u32;
                    } else {
                        errors.push(format!("{path}: Expected integer in range 0..=1000, got {n}"));
                    }
                }
            }
            unknown => errors.push(format!("niri.{unknown}: Unknown key")),
        }
    }
    Some(cfg)
}

fn parse_exec_config(
    val: &toml::Value,
    base_env: &IndexMap<String, String>,
    errors: &mut Vec<String>,
) -> Option<ExecConfig> {
    let table = expect_non_empty_table(val, "exec", errors)?;
    let mut inherit = true;
    let mut raw_overrides: IndexMap<String, String> = IndexMap::new();

    for (k, v) in table {
        match k.as_str() {
            "inherit-env-vars" => {
                if let Some(b) = expect_bool(v, "exec.inherit-env-vars", errors) {
                    inherit = b;
                }
            }
            "env-vars" => match v.as_table() {
                Some(env_tbl) => {
                    for (ek, ev) in env_tbl {
                        let epath = format!("exec.env-vars.{ek}");
                        if ek == "PWD" {
                            errors.push(format!("{epath}: Changing 'PWD' is not allowed"));
                            continue;
                        }
                        if let Some(s) = expect_string(ev, &epath, errors) {
                            raw_overrides.insert(ek.clone(), s.to_string());
                        }
                    }
                }
                None => errors.push(format!(
                    "exec.env-vars: Expected type is 'table', but actual type is '{}'",
                    toml_type_name(v)
                )),
            },
            unknown => errors.push(format!("exec.{unknown}: Unknown key")),
        }
    }

    let mut env_variables = if inherit {
        base_env.clone()
    } else {
        IndexMap::new()
    };

    // Cycle-safe interpolation matching upstream: lookup is base_env minus mutated keys, plus base_env[K].
    for (k, raw_v) in &raw_overrides {
        let mut lookup: IndexMap<String, String> = base_env
            .iter()
            .filter(|(bk, _)| !raw_overrides.contains_key(*bk))
            .map(|(bk, bv)| (bk.clone(), bv.clone()))
            .collect();
        if let Some(orig) = base_env.get(k) {
            lookup.insert(k.clone(), orig.clone());
        }
        match interpolate_env(raw_v, &lookup) {
            Ok(interpolated) => {
                env_variables.insert(k.clone(), interpolated);
            }
            Err(e) => {
                errors.push(format!("exec.env-vars.{k}: {e}"));
            }
        }
    }

    Some(ExecConfig {
        inherit_env_vars: inherit,
        env_variables,
    })
}

fn parse_workspace_to_monitor_assignment(
    val: &toml::Value,
    errors: &mut Vec<String>,
) -> IndexMap<String, Vec<MonitorDescription>> {
    let mut out = IndexMap::new();
    let Some(table) = val.as_table() else {
        errors.push(format!(
            "workspace-to-monitor-force-assignment: Expected type is 'table', but actual type is '{}'",
            toml_type_name(val)
        ));
        return out;
    };

    for (ws_key, v) in table {
        let path = format!("workspace-to-monitor-force-assignment.{ws_key}");
        let mut descs = Vec::new();
        match v {
            toml::Value::String(s) => match MonitorDescription::parse(s) {
                Ok(d) => descs.push(d),
                Err(e) => errors.push(format!("{path}: {e}")),
            },
            toml::Value::Integer(n) => match MonitorDescription::from_int(*n) {
                Ok(d) => descs.push(d),
                Err(e) => errors.push(format!("{path}: {e}")),
            },
            toml::Value::Array(arr) => {
                for (i, item) in arr.iter().enumerate() {
                    let ipath = format!("{path}[{i}]");
                    match item {
                        toml::Value::String(s) => match MonitorDescription::parse(s) {
                            Ok(d) => descs.push(d),
                            Err(e) => errors.push(format!("{ipath}: {e}")),
                        },
                        toml::Value::Integer(n) => match MonitorDescription::from_int(*n) {
                            Ok(d) => descs.push(d),
                            Err(e) => errors.push(format!("{ipath}: {e}")),
                        },
                        other => errors.push(format!(
                            "{ipath}: Expected string or integer, found '{}'",
                            toml_type_name(other)
                        )),
                    }
                }
            }
            other => errors.push(format!(
                "{path}: Expected string, integer, or array, found '{}'",
                toml_type_name(other)
            )),
        }
        out.insert(ws_key.clone(), descs);
    }
    out
}

fn parse_on_window_detected(
    val: &toml::Value,
    errors: &mut Vec<String>,
) -> Vec<OnWindowDetectedCallback> {
    let mut callbacks = Vec::new();
    let Some(arr) = expect_array(val, "on-window-detected", errors) else {
        return callbacks;
    };

    for (idx, item) in arr.iter().enumerate() {
        let path = format!("on-window-detected[{idx}]");
        let err_before = errors.len();

        let Some(tbl) = item.as_table() else {
            errors.push(format!(
                "{path}: Expected type is 'table', but actual type is '{}'",
                toml_type_name(item)
            ));
            continue;
        };
        if tbl.is_empty() {
            errors.push(format!("{path}: Empty table is not allowed here"));
        }

        let mut condition: Option<OnWindowDetectedCondition> = None;
        let mut check_further_callbacks = false;
        let mut run: Option<ShellExpr> = None;

        for (k, v) in tbl {
            let child_path = format!("{path}.{k}");
            match k.as_str() {
                "if" => match v {
                    toml::Value::String(s) => match parse_shell_expr(s, false, false) {
                        Ok(expr) => condition = Some(OnWindowDetectedCondition::Command(expr)),
                        Err(e) => errors.push(format!("{child_path}: {e}")),
                    },
                    toml::Value::Table(if_tbl) => {
                        if if_tbl.is_empty() {
                            errors.push(format!("{child_path}: Empty table is not allowed here"));
                        } else {
                            let mut matcher = WindowDetectedMatcher::default();
                            for (ik, iv) in if_tbl {
                                let ipath = format!("{child_path}.{ik}");
                                match ik.as_str() {
                                    "app-id" => {
                                        if let Some(s) = expect_string(iv, &ipath, errors) {
                                            matcher.app_id = Some(s.to_string());
                                        }
                                    }
                                    "app-name-regex-substring" => {
                                        if let Some(s) = expect_string(iv, &ipath, errors) {
                                            match CaseInsensitiveRegex::new(s) {
                                                Ok(r) => matcher.app_name_regex_substring = Some(r),
                                                Err(e) => errors.push(format!("{ipath}: {e}")),
                                            }
                                        }
                                    }
                                    "window-title-regex-substring" => {
                                        if let Some(s) = expect_string(iv, &ipath, errors) {
                                            match CaseInsensitiveRegex::new(s) {
                                                Ok(r) => matcher.window_title_regex_substring = Some(r),
                                                Err(e) => errors.push(format!("{ipath}: {e}")),
                                            }
                                        }
                                    }
                                    "workspace" => {
                                        if let Some(s) = expect_string(iv, &ipath, errors) {
                                            matcher.workspace = Some(s.to_string());
                                        }
                                    }
                                    "during-aerospace-startup" => {
                                        if let Some(b) = expect_bool(iv, &ipath, errors) {
                                            matcher.during_aerospace_startup = Some(b);
                                        }
                                    }
                                    unknown => errors.push(format!("{child_path}.{unknown}: Unknown key")),
                                }
                            }
                            condition = Some(OnWindowDetectedCondition::LegacyTable(matcher));
                        }
                    }
                    other => errors.push(format!(
                        "{child_path}: Expected table or command string, found '{}'",
                        toml_type_name(other)
                    )),
                },
                "check-further-callbacks" => {
                    if let Some(b) = expect_bool(v, &child_path, errors) {
                        check_further_callbacks = b;
                    }
                }
                "run" => {
                    run = parse_config_shell_value(v, &child_path, true, errors);
                }
                unknown => errors.push(format!("{path}.{unknown}: Unknown key")),
            }
        }

        let resolved_cond = condition.unwrap_or(OnWindowDetectedCondition::Command(ShellExpr::Empty));
        let is_empty_cond = matches!(
            resolved_cond,
            OnWindowDetectedCondition::Command(ShellExpr::Empty)
        );
        if is_empty_cond && !check_further_callbacks {
            errors.push(format!(
                "{path}: Omitting 'if' is error prone. You can use if = 'true' or set 'check-further-callbacks = true'"
            ));
        }

        if run.is_none() && !tbl.contains_key("run") {
            errors.push(format!("{path}: 'run' is mandatory key"));
        }

        if errors.len() == err_before {
            callbacks.push(OnWindowDetectedCallback {
                condition: resolved_cond,
                check_further_callbacks,
                run: run.unwrap_or(ShellExpr::Empty),
            });
        }
    }

    callbacks
}

/// Helper for `aerospace config --get <path>`.
pub fn query_config_tree(config: &Config) -> serde_json::Value {
    let mut mode_map = serde_json::Map::new();
    for (mode_name, mode) in &config.modes {
        let mut binding_map = serde_json::Map::new();
        for binding in mode.bindings.values() {
            let val = if binding.raw_commands.len() == 1 {
                serde_json::Value::String(binding.raw_commands[0].clone())
            } else {
                serde_json::Value::Array(
                    binding
                        .raw_commands
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                )
            };
            binding_map.insert(binding.description_with_key_notation.clone(), val);
        }
        let mut m_obj = serde_json::Map::new();
        m_obj.insert("binding".to_string(), serde_json::Value::Object(binding_map));
        mode_map.insert(mode_name.clone(), serde_json::Value::Object(m_obj));
    }

    let mut root = serde_json::Map::new();
    root.insert("mode".to_string(), serde_json::Value::Object(mode_map));
    root.insert("config-version".to_string(), serde_json::json!(config.config_version));
    root.insert("accordion-padding".to_string(), serde_json::json!(config.accordion_padding));
    root.insert("start-at-login".to_string(), serde_json::json!(config.start_at_login));
    root.insert("auto-reload-config".to_string(), serde_json::json!(config.auto_reload_config));
    root.insert(
        "enable-normalization-flatten-containers".to_string(),
        serde_json::json!(config.enable_normalization_flatten_containers),
    );
    root.insert(
        "enable-normalization-opposite-orientation-for-nested-containers".to_string(),
        serde_json::json!(config.enable_normalization_opposite_orientation_for_nested_containers),
    );
    root.insert(
        "persistent-workspaces".to_string(),
        serde_json::json!(config.persistent_workspaces.iter().collect::<Vec<_>>()),
    );
    root.insert(
        "focus-follows-mouse".to_string(),
        serde_json::json!({ "enabled": config.focus_follows_mouse_enabled }),
    );
    serde_json::Value::Object(root)
}

pub fn major_config_keys() -> Vec<&'static str> {
    vec![
        "mode",
        "config-version",
        "accordion-padding",
        "start-at-login",
        "auto-reload-config",
        "enable-normalization-flatten-containers",
        "enable-normalization-opposite-orientation-for-nested-containers",
        "persistent-workspaces",
        "focus-follows-mouse",
    ]
}

pub fn all_config_keys(config: &Config) -> Vec<String> {
    let mut keys = Vec::new();
    for k in major_config_keys() {
        keys.push(k.to_string());
    }
    for (mode_name, mode) in &config.modes {
        keys.push(format!("mode.{mode_name}"));
        keys.push(format!("mode.{mode_name}.binding"));
        for b in mode.bindings.values() {
            keys.push(format!(
                "mode.{mode_name}.binding.{}",
                b.description_with_key_notation
            ));
        }
    }
    keys
}

pub fn workspace_names_from_config(config: &Config) -> Vec<WorkspaceName> {
    config
        .persistent_workspaces
        .iter()
        .map(|s| WorkspaceName::from_unchecked(s.clone()))
        .collect()
}
