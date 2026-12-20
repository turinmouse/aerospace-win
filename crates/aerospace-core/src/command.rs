use crate::format::{parse_percent_interpolation, validate_format_string, FormatScope, FormatVar, StringOrVar};
use crate::model::{
    CardinalDirection, FocusDirection, MonitorDescription, NextPrev, WindowId, WorkspaceName,
};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy)]
pub struct ParseOptions {
    pub allow_exec_and_forget: bool,
    pub allow_eval: bool,
    pub in_config: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            allow_exec_and_forget: false,
            allow_eval: true,
            in_config: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseCmdError {
    Help(String),
    Err(String),
}

impl From<String> for ParseCmdError {
    fn from(s: String) -> Self {
        Self::Err(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnableState {
    On,
    Off,
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleState {
    On,
    Off,
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusBoundaries {
    Workspace,
    AllMonitorsOuterFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusBoundariesAction {
    Stop,
    Fail,
    WrapAroundTheWorkspace,
    WrapAroundAllMonitors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveBoundaries {
    Workspace,
    AllMonitorsOuterFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveBoundariesAction {
    Stop,
    Fail,
    CreateImplicitContainer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutArg {
    Accordion,
    Tiles,
    Niri,
    Horizontal,
    Vertical,
    HAccordion,
    VAccordion,
    HTiles,
    VTiles,
    HNiri,
    VNiri,
    Tiling,
    Floating,
}

impl LayoutArg {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "accordion" => Self::Accordion,
            "tiles" | "list" => Self::Tiles,
            "niri" | "scrolling" => Self::Niri,
            "horizontal" => Self::Horizontal,
            "vertical" => Self::Vertical,
            "h_accordion" => Self::HAccordion,
            "v_accordion" => Self::VAccordion,
            "h_tiles" | "h_list" => Self::HTiles,
            "v_tiles" | "v_list" => Self::VTiles,
            "h_niri" | "h_scrolling" => Self::HNiri,
            "v_niri" | "v_scrolling" => Self::VNiri,
            "tiling" => Self::Tiling,
            "floating" => Self::Floating,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorIdFilter {
    Focused,
    Mouse,
    All,
    Index(usize), // 0-based
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceFilter {
    Focused,
    Visible,
    Name(WorkspaceName),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorTarget {
    Directional(CardinalDirection),
    Relative(NextPrev),
    Patterns(Vec<MonitorDescription>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceTarget {
    Relative(NextPrev),
    Direct(WorkspaceName),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MousePosition {
    MonitorLazyCenter,
    MonitorForceCenter,
    WindowLazyCenter,
    WindowForceCenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeDimension {
    Smart,
    SmartOpposite,
    Width,
    Height,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeUnits {
    Set(u32),
    Add(u32),
    Subtract(u32),
    CyclePreset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitArg {
    Horizontal,
    Vertical,
    Opposite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackKind {
    OnWindowDetected,
    OnFocusChanged,
    OnFocusedMonitorChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubscribeEvent {
    FocusChanged,
    FocusedMonitorChanged,
    FocusedWorkspaceChanged,
    ModeChanged,
    WindowDetected,
    BindingTriggered,
}

impl SubscribeEvent {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "focus-changed" => Self::FocusChanged,
            "focused-monitor-changed" => Self::FocusedMonitorChanged,
            "focused-workspace-changed" => Self::FocusedWorkspaceChanged,
            "mode-changed" => Self::ModeChanged,
            "window-detected" => Self::WindowDetected,
            "binding-triggered" => Self::BindingTriggered,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FocusChanged => "focus-changed",
            Self::FocusedMonitorChanged => "focused-monitor-changed",
            Self::FocusedWorkspaceChanged => "focused-workspace-changed",
            Self::ModeChanged => "mode-changed",
            Self::WindowDetected => "window-detected",
            Self::BindingTriggered => "binding-triggered",
        }
    }

    pub fn all() -> Vec<Self> {
        vec![
            Self::FocusChanged,
            Self::FocusedMonitorChanged,
            Self::FocusedWorkspaceChanged,
            Self::ModeChanged,
            Self::WindowDetected,
            Self::BindingTriggered,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestOperator {
    Equals,
    RegexMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeAction {
    Up,
    Down,
    MuteToggle,
    MuteOn,
    MuteOff,
    Set(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigQueryMode {
    Get(String),
    MajorKeys,
    AllKeys,
    ConfigPath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusTarget {
    Direction(FocusDirection),
    WindowId(WindowId),
    DfsIndex(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmdArgs {
    BalanceSizes {
        workspace: Option<WorkspaceName>,
    },
    Close {
        quit_if_last_window: bool,
        window_id: Option<WindowId>,
    },
    CloseAllWindowsButCurrent {
        quit_if_last_window: bool,
    },
    Config {
        mode: ConfigQueryMode,
        keys: bool,
        json: bool,
    },
    DebugWindows {
        window_id: Option<WindowId>,
    },
    Echo {
        stderr: bool,
        window_id: Option<WindowId>,
        args: Vec<String>,
    },
    Enable {
        state: EnableState,
        fail_if_noop: bool,
    },
    Eval {
        stdin: bool,
        expr: String,
    },
    ExecAndForget {
        script: String,
    },
    False,
    FlattenWorkspaceTree {
        workspace: Option<WorkspaceName>,
    },
    Focus {
        target: FocusTarget,
        ignore_floating: bool,
        boundaries: FocusBoundaries,
        boundaries_action: FocusBoundariesAction,
        fail_if_fullscreen: bool,
        fail_if_macos_native_fullscreen: bool,
    },
    FocusBackAndForth,
    FocusMonitor {
        wrap_around: bool,
        target: MonitorTarget,
    },
    Fullscreen {
        state: ToggleState,
        no_outer_gaps: bool,
        fail_if_noop: bool,
        window_id: Option<WindowId>,
    },
    JoinWith {
        direction: CardinalDirection,
        window_id: Option<WindowId>,
    },
    Layout {
        layouts: Vec<LayoutArg>,
        window_id: Option<WindowId>,
        workspace: Option<WorkspaceName>,
        root: bool,
        fail_if_noop: bool,
        for_next_detected_window: bool,
    },
    ListApps {
        macos_native_hidden: Option<bool>,
        format: String,
        count: bool,
        json: bool,
    },
    ListExecEnvVars,
    ListModes {
        count: bool,
        current: bool,
        json: bool,
    },
    ListMonitors {
        focused: Option<bool>,
        mouse: Option<bool>,
        format: String,
        count: bool,
        json: bool,
    },
    ListWindows {
        all: bool,
        focused: bool,
        monitors: Vec<MonitorIdFilter>,
        workspaces: Vec<WorkspaceFilter>,
        pid: Option<i32>,
        app_bundle_id: Option<String>,
        format: String,
        count: bool,
        json: bool,
    },
    ListWorkspaces {
        all: bool,
        focused: bool,
        visible: Option<bool>,
        empty: Option<bool>,
        monitors: Vec<MonitorIdFilter>,
        format: String,
        count: bool,
        json: bool,
    },
    MacosNativeFullscreen {
        state: ToggleState,
        fail_if_noop: bool,
        window_id: Option<WindowId>,
    },
    MacosNativeMinimize {
        window_id: Option<WindowId>,
    },
    Mode {
        target: String,
    },
    Move {
        direction: CardinalDirection,
        window_id: Option<WindowId>,
        boundaries: MoveBoundaries,
        boundaries_action: MoveBoundariesAction,
        fail_if_fullscreen: bool,
        fail_if_macos_native_fullscreen: bool,
    },
    MoveMouse {
        position: MousePosition,
        fail_if_noop: bool,
    },
    MoveNodeToMonitor {
        wrap_around: bool,
        window_id: Option<WindowId>,
        focus_follows_window: bool,
        fail_if_noop: bool,
        target: MonitorTarget,
    },
    MoveNodeToWorkspace {
        wrap_around: bool,
        fail_if_noop: bool,
        window_id: Option<WindowId>,
        focus_follows_window: bool,
        explicit_stdin: Option<bool>,
        target: WorkspaceTarget,
    },
    MoveWorkspaceToMonitor {
        wrap_around: bool,
        workspace: Option<WorkspaceName>,
        target: MonitorTarget,
    },
    ReloadConfig {
        no_gui: bool,
        dry_run: bool,
        warnings_as_errors: bool,
    },
    Resize {
        dimension: ResizeDimension,
        units: ResizeUnits,
        window_id: Option<WindowId>,
    },
    RunCallback {
        callback: CallbackKind,
        for_every_window: bool,
        window_id: Option<WindowId>,
    },
    Split {
        split: SplitArg,
        window_id: Option<WindowId>,
    },
    Subscribe {
        events: Vec<SubscribeEvent>,
        send_initial: bool,
    },
    SummonWorkspace {
        workspace: WorkspaceName,
        fail_if_noop: bool,
    },
    Swap {
        direction: FocusDirection,
        swap_focus: bool,
        wrap_around: bool,
        window_id: Option<WindowId>,
    },
    Test {
        negated: bool,
        lhs: FormatVar,
        operator: TestOperator,
        rhs: String,
    },
    TriggerBinding {
        mode: String,
        binding: String,
    },
    True,
    Volume {
        no_gui: bool,
        action: VolumeAction,
    },
    Workspace {
        auto_back_and_forth: bool,
        wrap_around: bool,
        fail_if_noop: bool,
        explicit_stdin: Option<bool>,
        target: WorkspaceTarget,
    },
    WorkspaceBackAndForth,
}

pub const ALL_SUBCOMMANDS: &[&str] = &[
    "balance-sizes",
    "close",
    "close-all-windows-but-current",
    "config",
    "debug-windows",
    "echo",
    "enable",
    "eval",
    "exec-and-forget",
    "false",
    "flatten-workspace-tree",
    "focus",
    "focus-back-and-forth",
    "focus-monitor",
    "fullscreen",
    "join-with",
    "layout",
    "list-apps",
    "list-exec-env-vars",
    "list-modes",
    "list-monitors",
    "list-windows",
    "list-workspaces",
    "macos-native-fullscreen",
    "macos-native-minimize",
    "mode",
    "move",
    "move-mouse",
    "move-node-to-monitor",
    "move-node-to-workspace",
    "move-workspace-to-monitor",
    "reload-config",
    "resize",
    "run-callback",
    "split",
    "subscribe",
    "summon-workspace",
    "swap",
    "test",
    "test-not",
    "trigger-binding",
    "true",
    "volume",
    "workspace",
    "workspace-back-and-forth",
];

pub fn root_usage() -> String {
    let mut s = String::from("USAGE: aerospace [-h|--help] [-v|--version] <subcommand> [<args>...]\n\nSUBCOMMANDS:\n");
    for cmd in ALL_SUBCOMMANDS {
        s.push_str(&format!("    {cmd}\n"));
    }
    s
}

struct Cursor<'a> {
    args: &'a [String],
    idx: usize,
    saw_double_dash: bool,
    seen_flags: HashSet<String>,
    allow_negative_number_as_pos: bool,
}

impl<'a> Cursor<'a> {
    fn new(args: &'a [String], allow_negative_number_as_pos: bool) -> Self {
        Self {
            args,
            idx: 0,
            saw_double_dash: false,
            seen_flags: HashSet::new(),
            allow_negative_number_as_pos,
        }
    }

    fn peek(&self) -> Option<&'a str> {
        self.args.get(self.idx).map(|s| s.as_str())
    }

    fn next(&mut self) -> Option<&'a str> {
        let s = self.args.get(self.idx).map(|s| s.as_str())?;
        self.idx += 1;
        Some(s)
    }

    fn is_flag(&self, s: &str) -> bool {
        if self.saw_double_dash || s == "-" || s == "--" {
            return false;
        }
        if !s.starts_with('-') {
            return false;
        }
        if self.allow_negative_number_as_pos && s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        true
    }

    fn mark_flag(&mut self, canonical: &str) -> Result<(), ParseCmdError> {
        if !self.seen_flags.insert(canonical.to_string()) {
            return Err(ParseCmdError::Err(format!("Duplicated flag '{canonical}'")));
        }
        Ok(())
    }

    fn next_value(&mut self, flag: &str) -> Result<&'a str, ParseCmdError> {
        match self.peek() {
            Some(v) if !self.is_flag(v) && v != "--" => Ok(self.next().unwrap()),
            _ => Err(ParseCmdError::Err(format!("'{flag}' requires a value"))),
        }
    }

    fn next_optional_no(&mut self) -> bool {
        if self.peek() == Some("no") {
            self.next();
            false
        } else {
            true
        }
    }

    fn next_window_id(&mut self, flag: &str) -> Result<WindowId, ParseCmdError> {
        let raw = self.next_value(flag)?;
        let id = raw
            .parse::<u64>()
            .map_err(|_| ParseCmdError::Err(format!("Can't parse window-id '{raw}' as unsigned integer")))?;
        Ok(WindowId(id))
    }

    fn next_workspace_name(&mut self, flag: &str) -> Result<WorkspaceName, ParseCmdError> {
        let raw = self.next_value(flag)?;
        WorkspaceName::parse(raw).map_err(ParseCmdError::Err)
    }

    fn collect_multi_values(&mut self, flag: &str) -> Result<Vec<&'a str>, ParseCmdError> {
        let mut vals = Vec::new();
        while let Some(v) = self.peek() {
            if self.is_flag(v) || v == "--" {
                break;
            }
            vals.push(self.next().unwrap());
        }
        if vals.is_empty() {
            return Err(ParseCmdError::Err(format!("'{flag}' requires at least one value")));
        }
        Ok(vals)
    }
}

fn check_help_flag(subcommand: &str, rest: &[String]) -> Result<(), ParseCmdError> {
    for arg in rest {
        if arg == "--" {
            break;
        }
        if arg == "-h" || arg == "--help" {
            return Err(ParseCmdError::Help(format!(
                "USAGE: aerospace {subcommand} [options] [args...]"
            )));
        }
    }
    Ok(())
}

pub fn parse_cmd_args(words: &[String], opts: ParseOptions) -> Result<CmdArgs, ParseCmdError> {
    if words.is_empty() {
        return Err(ParseCmdError::Err("Empty command".to_string()));
    }
    let sub = words[0].as_str();
    let rest = &words[1..];
    check_help_flag(sub, rest)?;

    match sub {
        "balance-sizes" => parse_balance_sizes(rest),
        "close" => parse_close(rest),
        "close-all-windows-but-current" => parse_close_all_but_current(rest),
        "config" => parse_config_cmd(rest),
        "debug-windows" => parse_debug_windows(rest),
        "echo" => parse_echo(rest),
        "enable" => parse_enable(rest),
        "eval" => {
            if !opts.allow_eval {
                return Err(ParseCmdError::Err("'eval' command is not allowed here".to_string()));
            }
            parse_eval(rest)
        }
        "exec-and-forget" => {
            if !opts.allow_exec_and_forget {
                return Err(ParseCmdError::Err(
                    "'exec-and-forget' is only allowed in config bindings and callbacks".to_string(),
                ));
            }
            Ok(CmdArgs::ExecAndForget {
                script: rest.join(" "),
            })
        }
        "false" => {
            ensure_no_args(sub, rest)?;
            Ok(CmdArgs::False)
        }
        "flatten-workspace-tree" => parse_flatten_workspace_tree(rest),
        "focus" => parse_focus(rest),
        "focus-back-and-forth" => {
            ensure_no_args(sub, rest)?;
            Ok(CmdArgs::FocusBackAndForth)
        }
        "focus-monitor" => parse_focus_monitor(rest),
        "fullscreen" => parse_fullscreen(rest),
        "join-with" => parse_join_with(rest),
        "layout" => parse_layout(rest),
        "list-apps" => parse_list_apps(rest),
        "list-exec-env-vars" => {
            ensure_no_args(sub, rest)?;
            Ok(CmdArgs::ListExecEnvVars)
        }
        "list-modes" => parse_list_modes(rest),
        "list-monitors" => parse_list_monitors(rest),
        "list-windows" => parse_list_windows(rest),
        "list-workspaces" => parse_list_workspaces(rest),
        "macos-native-fullscreen" => parse_macos_native_fullscreen(rest),
        "macos-native-minimize" => parse_macos_native_minimize(rest),
        "mode" => parse_mode(rest),
        "move" | "move-through" => parse_move(rest),
        "move-mouse" => parse_move_mouse(rest),
        "move-node-to-monitor" => parse_move_node_to_monitor(rest),
        "move-node-to-workspace" => parse_move_node_to_workspace(rest),
        "move-workspace-to-monitor" => parse_move_workspace_to_monitor(rest, false),
        "move-workspace-to-display" => parse_move_workspace_to_monitor(rest, true),
        "reload-config" => parse_reload_config(rest),
        "resize" => parse_resize(rest),
        "run-callback" => parse_run_callback(rest),
        "split" => parse_split(rest),
        "subscribe" => parse_subscribe(rest),
        "summon-workspace" => parse_summon_workspace(rest),
        "swap" => parse_swap(rest),
        "test" => parse_test(rest, false),
        "test-not" => parse_test(rest, true),
        "trigger-binding" => parse_trigger_binding(rest),
        "true" => {
            ensure_no_args(sub, rest)?;
            Ok(CmdArgs::True)
        }
        "volume" => parse_volume(rest),
        "workspace" => parse_workspace(rest),
        "workspace-back-and-forth" => {
            ensure_no_args(sub, rest)?;
            Ok(CmdArgs::WorkspaceBackAndForth)
        }
        other => Err(ParseCmdError::Err(format!("Unrecognized subcommand '{other}'"))),
    }
}

fn ensure_no_args(sub: &str, rest: &[String]) -> Result<(), ParseCmdError> {
    if !rest.is_empty() {
        return Err(ParseCmdError::Err(format!(
            "'{sub}' takes no arguments, found '{}'",
            rest[0]
        )));
    }
    Ok(())
}

fn parse_balance_sizes(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut workspace = None;
    while let Some(tok) = c.next() {
        match tok {
            "--workspace" => {
                c.mark_flag("--workspace")?;
                workspace = Some(c.next_workspace_name("--workspace")?);
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'balance-sizes'"))),
        }
    }
    Ok(CmdArgs::BalanceSizes { workspace })
}

fn parse_close(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut quit_if_last_window = false;
    let mut window_id = None;
    while let Some(tok) = c.next() {
        match tok {
            "--quit-if-last-window" => {
                c.mark_flag("--quit-if-last-window")?;
                quit_if_last_window = true;
            }
            "--window-id" => {
                c.mark_flag("--window-id")?;
                window_id = Some(c.next_window_id("--window-id")?);
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'close'"))),
        }
    }
    Ok(CmdArgs::Close {
        quit_if_last_window,
        window_id,
    })
}

fn parse_close_all_but_current(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut quit_if_last_window = false;
    while let Some(tok) = c.next() {
        match tok {
            "--quit-if-last-window" => {
                c.mark_flag("--quit-if-last-window")?;
                quit_if_last_window = true;
            }
            other => {
                return Err(ParseCmdError::Err(format!(
                    "Unknown argument '{other}' for 'close-all-windows-but-current'"
                )))
            }
        }
    }
    Ok(CmdArgs::CloseAllWindowsButCurrent { quit_if_last_window })
}

fn parse_config_cmd(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut mode: Option<ConfigQueryMode> = None;
    let mut keys = false;
    let mut json = false;
    while let Some(tok) = c.next() {
        match tok {
            "--get" => {
                c.mark_flag("--get")?;
                if mode.is_some() {
                    return Err(ParseCmdError::Err(
                        "Only one of --get, --major-keys, --all-keys, --config-path can be specified".to_string(),
                    ));
                }
                mode = Some(ConfigQueryMode::Get(c.next_value("--get")?.to_string()));
            }
            "--major-keys" => {
                c.mark_flag("--major-keys")?;
                if mode.is_some() {
                    return Err(ParseCmdError::Err(
                        "Only one of --get, --major-keys, --all-keys, --config-path can be specified".to_string(),
                    ));
                }
                mode = Some(ConfigQueryMode::MajorKeys);
            }
            "--all-keys" => {
                c.mark_flag("--all-keys")?;
                if mode.is_some() {
                    return Err(ParseCmdError::Err(
                        "Only one of --get, --major-keys, --all-keys, --config-path can be specified".to_string(),
                    ));
                }
                mode = Some(ConfigQueryMode::AllKeys);
            }
            "--config-path" => {
                c.mark_flag("--config-path")?;
                if mode.is_some() {
                    return Err(ParseCmdError::Err(
                        "Only one of --get, --major-keys, --all-keys, --config-path can be specified".to_string(),
                    ));
                }
                mode = Some(ConfigQueryMode::ConfigPath);
            }
            "--keys" => {
                c.mark_flag("--keys")?;
                keys = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'config'"))),
        }
    }
    let mode = mode.ok_or_else(|| {
        ParseCmdError::Err("Mandatory option is not specified (--get|--major-keys|--all-keys|--config-path)".to_string())
    })?;
    if (keys || json) && !matches!(mode, ConfigQueryMode::Get(_)) {
        return Err(ParseCmdError::Err("'--keys' and '--json' require '--get'".to_string()));
    }
    Ok(CmdArgs::Config { mode, keys, json })
}

fn parse_debug_windows(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    while let Some(tok) = c.next() {
        match tok {
            "--window-id" => {
                c.mark_flag("--window-id")?;
                window_id = Some(c.next_window_id("--window-id")?);
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'debug-windows'"))),
        }
    }
    Ok(CmdArgs::DebugWindows { window_id })
}

fn parse_echo(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut stderr = false;
    let mut window_id = None;
    let mut args = Vec::new();
    while let Some(tok) = c.next() {
        if !c.saw_double_dash {
            match tok {
                "--" => {
                    c.saw_double_dash = true;
                    continue;
                }
                "--stderr" => {
                    c.mark_flag("--stderr")?;
                    stderr = true;
                    continue;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                    continue;
                }
                other => {
                    return Err(ParseCmdError::Err(format!(
                        "'echo' requires '--' before positional arguments (unexpected '{other}')"
                    )))
                }
            }
        }
        // Validate percent interpolation syntax up front.
        parse_percent_interpolation(tok).map_err(ParseCmdError::Err)?;
        args.push(tok.to_string());
    }
    if !c.saw_double_dash {
        return Err(ParseCmdError::Err("'echo' requires '--' before message arguments".to_string()));
    }
    if args.is_empty() {
        return Err(ParseCmdError::Err("'echo' requires at least one string argument".to_string()));
    }
    Ok(CmdArgs::Echo {
        stderr,
        window_id,
        args,
    })
}

fn parse_enable(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut fail_if_noop = false;
    let mut state = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'enable'"))),
            }
        } else {
            if state.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'enable'")));
            }
            state = Some(match tok {
                "on" => EnableState::On,
                "off" => EnableState::Off,
                "toggle" => EnableState::Toggle,
                other => return Err(ParseCmdError::Err(format!("Can't parse '{other}'. Possible values: (on|off|toggle)"))),
            });
        }
    }
    let state = state.ok_or_else(|| ParseCmdError::Err("Mandatory argument (on|off|toggle) is missing".to_string()))?;
    if fail_if_noop && state == EnableState::Toggle {
        return Err(ParseCmdError::Err("'--fail-if-noop' is incompatible with 'toggle'".to_string()));
    }
    Ok(CmdArgs::Enable { state, fail_if_noop })
}

fn parse_eval(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut stdin = false;
    let mut expr = None;
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--stdin" => {
                    c.mark_flag("--stdin")?;
                    stdin = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'eval'"))),
            }
        } else {
            if expr.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'eval'")));
            }
            expr = Some(tok.to_string());
        }
    }
    let expr = expr.ok_or_else(|| ParseCmdError::Err("'eval' requires a command expression".to_string()))?;
    Ok(CmdArgs::Eval { stdin, expr })
}

fn parse_flatten_workspace_tree(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut workspace = None;
    while let Some(tok) = c.next() {
        match tok {
            "--workspace" => {
                c.mark_flag("--workspace")?;
                workspace = Some(c.next_workspace_name("--workspace")?);
            }
            other => {
                return Err(ParseCmdError::Err(format!(
                    "Unknown argument '{other}' for 'flatten-workspace-tree'"
                )))
            }
        }
    }
    Ok(CmdArgs::FlattenWorkspaceTree { workspace })
}

fn parse_focus(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut ignore_floating = false;
    let mut window_id = None;
    let mut dfs_index = None;
    let mut boundaries: Option<FocusBoundaries> = None;
    let mut boundaries_action: Option<FocusBoundariesAction> = None;
    let mut wrap_around = false;
    let mut fail_if_fullscreen = false;
    let mut fail_if_macos_native_fullscreen = false;
    let mut direction: Option<FocusDirection> = None;

    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--ignore-floating" => {
                    c.mark_flag("--ignore-floating")?;
                    ignore_floating = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                "--dfs-index" => {
                    c.mark_flag("--dfs-index")?;
                    let raw = c.next_value("--dfs-index")?;
                    dfs_index = Some(
                        raw.parse::<u32>()
                            .map_err(|_| ParseCmdError::Err(format!("Can't parse --dfs-index '{raw}' as u32")))?,
                    );
                }
                "--boundaries" => {
                    c.mark_flag("--boundaries")?;
                    boundaries = Some(match c.next_value("--boundaries")? {
                        "workspace" => FocusBoundaries::Workspace,
                        "all-monitors-outer-frame" => FocusBoundaries::AllMonitorsOuterFrame,
                        v => {
                            return Err(ParseCmdError::Err(format!(
                                "Unknown --boundaries '{v}'. Possible values: (workspace|all-monitors-outer-frame)"
                            )))
                        }
                    });
                }
                "--boundaries-action" => {
                    c.mark_flag("--boundaries-action")?;
                    boundaries_action = Some(match c.next_value("--boundaries-action")? {
                        "stop" => FocusBoundariesAction::Stop,
                        "fail" => FocusBoundariesAction::Fail,
                        "wrap-around-the-workspace" => FocusBoundariesAction::WrapAroundTheWorkspace,
                        "wrap-around-all-monitors" => FocusBoundariesAction::WrapAroundAllMonitors,
                        v => {
                            return Err(ParseCmdError::Err(format!(
                                "Unknown --boundaries-action '{v}'"
                            )))
                        }
                    });
                }
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--fail-if-fullscreen" => {
                    c.mark_flag("--fail-if-fullscreen")?;
                    fail_if_fullscreen = true;
                }
                "--fail-if-macos-native-fullscreen" => {
                    c.mark_flag("--fail-if-macos-native-fullscreen")?;
                    fail_if_macos_native_fullscreen = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'focus'"))),
            }
        } else {
            if direction.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'focus'")));
            }
            direction = Some(
                FocusDirection::parse(tok)
                    .ok_or_else(|| ParseCmdError::Err(format!("Can't parse direction '{tok}'")))?,
            );
        }
    }

    if wrap_around && (boundaries.is_some() || boundaries_action.is_some()) {
        return Err(ParseCmdError::Err(
            "'--wrap-around' conflicts with '--boundaries' and '--boundaries-action'".to_string(),
        ));
    }

    let targets_count = direction.is_some() as u8 + window_id.is_some() as u8 + dfs_index.is_some() as u8;
    if targets_count == 0 {
        return Err(ParseCmdError::Err(
            "Mandatory argument is missing (direction, --window-id, or --dfs-index)".to_string(),
        ));
    }
    if targets_count > 1 {
        return Err(ParseCmdError::Err(
            "Direction, --window-id, and --dfs-index are mutually exclusive".to_string(),
        ));
    }

    let has_other_flags = ignore_floating
        || boundaries.is_some()
        || boundaries_action.is_some()
        || wrap_around
        || fail_if_fullscreen
        || fail_if_macos_native_fullscreen;

    let target = if let Some(id) = window_id {
        if has_other_flags {
            return Err(ParseCmdError::Err("'--window-id' is incompatible with other flags".to_string()));
        }
        FocusTarget::WindowId(id)
    } else if let Some(idx) = dfs_index {
        if has_other_flags {
            return Err(ParseCmdError::Err("'--dfs-index' is incompatible with other flags".to_string()));
        }
        FocusTarget::DfsIndex(idx)
    } else {
        FocusTarget::Direction(direction.unwrap())
    };

    let resolved_boundaries = boundaries.unwrap_or(FocusBoundaries::Workspace);
    let resolved_action = if wrap_around {
        FocusBoundariesAction::WrapAroundTheWorkspace
    } else {
        boundaries_action.unwrap_or(FocusBoundariesAction::Stop)
    };

    if resolved_boundaries == FocusBoundaries::Workspace
        && resolved_action == FocusBoundariesAction::WrapAroundAllMonitors
    {
        return Err(ParseCmdError::Err(
            "'--boundaries workspace' cannot be combined with '--boundaries-action wrap-around-all-monitors'"
                .to_string(),
        ));
    }

    if let FocusTarget::Direction(d) = target {
        let is_cardinal = matches!(d, FocusDirection::Cardinal(_));
        if !is_cardinal && (fail_if_fullscreen || fail_if_macos_native_fullscreen) {
            return Err(ParseCmdError::Err(
                "'--fail-if-fullscreen' requires cardinal direction (left|down|up|right)".to_string(),
            ));
        }
        if !is_cardinal && resolved_boundaries != FocusBoundaries::Workspace {
            return Err(ParseCmdError::Err(
                "'dfs-next'/'dfs-prev' only supports '--boundaries workspace'".to_string(),
            ));
        }
    }

    Ok(CmdArgs::Focus {
        target,
        ignore_floating,
        boundaries: resolved_boundaries,
        boundaries_action: resolved_action,
        fail_if_fullscreen,
        fail_if_macos_native_fullscreen,
    })
}

fn parse_monitor_target_words(words: &[&str], saw_double_dash: bool) -> Result<MonitorTarget, ParseCmdError> {
    if words.is_empty() {
        return Err(ParseCmdError::Err("Monitor target is mandatory".to_string()));
    }
    if !saw_double_dash && words.len() == 1 {
        if let Some(dir) = CardinalDirection::parse(words[0]) {
            return Ok(MonitorTarget::Directional(dir));
        }
        if let Some(np) = NextPrev::parse(words[0]) {
            return Ok(MonitorTarget::Relative(np));
        }
    }
    let mut patterns = Vec::with_capacity(words.len());
    for w in words {
        patterns.push(MonitorDescription::parse(w).map_err(ParseCmdError::Err)?);
    }
    Ok(MonitorTarget::Patterns(patterns))
}

fn parse_focus_monitor(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut wrap_around = false;
    let mut pos = Vec::new();
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'focus-monitor'"))),
            }
        } else {
            pos.push(tok);
        }
    }
    let target = parse_monitor_target_words(&pos, c.saw_double_dash)?;
    if wrap_around && matches!(target, MonitorTarget::Patterns(_)) {
        return Err(ParseCmdError::Err(
            "'--wrap-around' is incompatible with monitor patterns".to_string(),
        ));
    }
    Ok(CmdArgs::FocusMonitor { wrap_around, target })
}

fn parse_fullscreen(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut no_outer_gaps = false;
    let mut fail_if_noop = false;
    let mut window_id = None;
    let mut state = ToggleState::Toggle;
    let mut saw_state = false;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--no-outer-gaps" => {
                    c.mark_flag("--no-outer-gaps")?;
                    no_outer_gaps = true;
                }
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'fullscreen'"))),
            }
        } else {
            if saw_state {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'fullscreen'")));
            }
            saw_state = true;
            state = match tok {
                "on" => ToggleState::On,
                "off" => ToggleState::Off,
                other => return Err(ParseCmdError::Err(format!("Can't parse '{other}'. Possible values: (on|off)"))),
            };
        }
    }
    if no_outer_gaps && state == ToggleState::Off {
        return Err(ParseCmdError::Err("'--no-outer-gaps' is incompatible with 'off'".to_string()));
    }
    if fail_if_noop && state == ToggleState::Toggle {
        return Err(ParseCmdError::Err("'--fail-if-noop' requires explicit 'on' or 'off'".to_string()));
    }
    Ok(CmdArgs::Fullscreen {
        state,
        no_outer_gaps,
        fail_if_noop,
        window_id,
    })
}

fn parse_join_with(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    let mut direction = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'join-with'"))),
            }
        } else {
            if direction.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'join-with'")));
            }
            direction = Some(
                CardinalDirection::parse(tok)
                    .ok_or_else(|| ParseCmdError::Err(format!("Can't parse direction '{tok}'")))?,
            );
        }
    }
    let direction = direction.ok_or_else(|| ParseCmdError::Err("Mandatory direction is missing".to_string()))?;
    Ok(CmdArgs::JoinWith { direction, window_id })
}

fn parse_layout(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    let mut workspace = None;
    let mut root = false;
    let mut fail_if_noop = false;
    let mut for_next_detected_window = false;
    let mut layouts = Vec::new();

    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                "--workspace" => {
                    c.mark_flag("--workspace")?;
                    workspace = Some(c.next_workspace_name("--workspace")?);
                }
                "--root" => {
                    c.mark_flag("--root")?;
                    root = true;
                }
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                "--for-next-detected-window" => {
                    c.mark_flag("--for-next-detected-window")?;
                    for_next_detected_window = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'layout'"))),
            }
        } else {
            let arg = LayoutArg::parse(tok)
                .ok_or_else(|| ParseCmdError::Err(format!("Can't parse layout '{tok}'")))?;
            layouts.push(arg);
        }
    }

    if layouts.is_empty() {
        return Err(ParseCmdError::Err("At least one layout argument is required".to_string()));
    }
    if window_id.is_some() && workspace.is_some() {
        return Err(ParseCmdError::Err("'--window-id' conflicts with '--workspace'".to_string()));
    }
    if for_next_detected_window {
        if window_id.is_some() || workspace.is_some() || root || fail_if_noop {
            return Err(ParseCmdError::Err(
                "'--for-next-detected-window' cannot be combined with other flags".to_string(),
            ));
        }
        if layouts.len() != 1 || !matches!(layouts[0], LayoutArg::Tiling | LayoutArg::Floating) {
            return Err(ParseCmdError::Err(
                "'--for-next-detected-window' requires a single 'tiling' or 'floating' argument".to_string(),
            ));
        }
    }
    if root && layouts.iter().any(|l| matches!(l, LayoutArg::Tiling | LayoutArg::Floating)) {
        return Err(ParseCmdError::Err(
            "'--root' is incompatible with 'tiling' and 'floating'".to_string(),
        ));
    }
    if workspace.is_some() && !root {
        return Err(ParseCmdError::Err("'--workspace' requires '--root'".to_string()));
    }
    if fail_if_noop && layouts.len() != 1 {
        return Err(ParseCmdError::Err(
            "'--fail-if-noop' is only allowed with a single layout argument".to_string(),
        ));
    }

    Ok(CmdArgs::Layout {
        layouts,
        window_id,
        workspace,
        root,
        fail_if_noop,
        for_next_detected_window,
    })
}

fn parse_list_apps(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut macos_native_hidden = None;
    let mut format: Option<String> = None;
    let mut count = false;
    let mut json = false;
    while let Some(tok) = c.next() {
        match tok {
            "--macos-native-hidden" => {
                c.mark_flag("--macos-native-hidden")?;
                macos_native_hidden = Some(c.next_optional_no());
            }
            "--format" => {
                c.mark_flag("--format")?;
                format = Some(c.next_value("--format")?.to_string());
            }
            "--count" => {
                c.mark_flag("--count")?;
                count = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'list-apps'"))),
        }
    }
    if count && (format.is_some() || json) {
        return Err(ParseCmdError::Err("'--count' conflicts with '--format' and '--json'".to_string()));
    }
    let resolved_fmt = format.unwrap_or_else(|| {
        if json {
            "%{app-pid} %{app-bundle-id} %{app-name}".to_string()
        } else {
            "%{app-pid}%{right-padding} | %{app-bundle-id}%{right-padding} | %{app-name}".to_string()
        }
    });
    validate_format_string(&resolved_fmt, FormatScope::App, json).map_err(ParseCmdError::Err)?;
    Ok(CmdArgs::ListApps {
        macos_native_hidden,
        format: resolved_fmt,
        count,
        json,
    })
}

fn parse_list_modes(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut count = false;
    let mut current = false;
    let mut json = false;
    while let Some(tok) = c.next() {
        match tok {
            "--count" => {
                c.mark_flag("--count")?;
                count = true;
            }
            "--current" => {
                c.mark_flag("--current")?;
                current = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'list-modes'"))),
        }
    }
    if count && (current || json) {
        return Err(ParseCmdError::Err("'--count' conflicts with '--current' and '--json'".to_string()));
    }
    Ok(CmdArgs::ListModes { count, current, json })
}

fn parse_list_monitors(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut focused = None;
    let mut mouse = None;
    let mut format = None;
    let mut count = false;
    let mut json = false;
    while let Some(tok) = c.next() {
        match tok {
            "--focused" => {
                c.mark_flag("--focused")?;
                focused = Some(c.next_optional_no());
            }
            "--mouse" => {
                c.mark_flag("--mouse")?;
                mouse = Some(c.next_optional_no());
            }
            "--format" => {
                c.mark_flag("--format")?;
                format = Some(c.next_value("--format")?.to_string());
            }
            "--count" => {
                c.mark_flag("--count")?;
                count = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'list-monitors'"))),
        }
    }
    if count && (format.is_some() || json) {
        return Err(ParseCmdError::Err("'--count' conflicts with '--format' and '--json'".to_string()));
    }
    let resolved_fmt = format.unwrap_or_else(|| {
        if json {
            "%{monitor-id} %{monitor-name}".to_string()
        } else {
            "%{monitor-id}%{right-padding} | %{monitor-name}".to_string()
        }
    });
    validate_format_string(&resolved_fmt, FormatScope::Monitor, json).map_err(ParseCmdError::Err)?;
    Ok(CmdArgs::ListMonitors {
        focused,
        mouse,
        format: resolved_fmt,
        count,
        json,
    })
}

fn parse_monitor_id_filter(raw: &str) -> Result<MonitorIdFilter, ParseCmdError> {
    match raw {
        "focused" => Ok(MonitorIdFilter::Focused),
        "mouse" => Ok(MonitorIdFilter::Mouse),
        "all" => Ok(MonitorIdFilter::All),
        other => {
            let n = other
                .parse::<usize>()
                .map_err(|_| ParseCmdError::Err(format!("Can't parse monitor id '{other}'")))?;
            if n < 1 {
                return Err(ParseCmdError::Err("Monitor ids are 1-based".to_string()));
            }
            Ok(MonitorIdFilter::Index(n - 1))
        }
    }
}

fn parse_list_windows(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut all = false;
    let mut focused = false;
    let mut monitors = Vec::new();
    let mut workspaces = Vec::new();
    let mut pid = None;
    let mut app_bundle_id = None;
    let mut format = None;
    let mut count = false;
    let mut json = false;

    while let Some(tok) = c.next() {
        match tok {
            "--all" => {
                c.mark_flag("--all")?;
                all = true;
            }
            "--focused" => {
                c.mark_flag("--focused")?;
                focused = true;
            }
            "--monitor" => {
                c.mark_flag("--monitor")?;
                for v in c.collect_multi_values("--monitor")? {
                    monitors.push(parse_monitor_id_filter(v)?);
                }
            }
            "--workspace" => {
                c.mark_flag("--workspace")?;
                for v in c.collect_multi_values("--workspace")? {
                    workspaces.push(match v {
                        "focused" => WorkspaceFilter::Focused,
                        "visible" => WorkspaceFilter::Visible,
                        name => WorkspaceFilter::Name(WorkspaceName::parse(name).map_err(ParseCmdError::Err)?),
                    });
                }
            }
            "--pid" => {
                c.mark_flag("--pid")?;
                let raw = c.next_value("--pid")?;
                pid = Some(
                    raw.parse::<i32>()
                        .map_err(|_| ParseCmdError::Err(format!("Can't parse pid '{raw}'")))?,
                );
            }
            "--app-bundle-id" | "--app-id" => {
                c.mark_flag("--app-bundle-id")?;
                app_bundle_id = Some(c.next_value(tok)?.to_string());
            }
            "--format" => {
                c.mark_flag("--format")?;
                format = Some(c.next_value("--format")?.to_string());
            }
            "--count" => {
                c.mark_flag("--count")?;
                count = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'list-windows'"))),
        }
    }

    let has_filters = !monitors.is_empty() || !workspaces.is_empty() || pid.is_some() || app_bundle_id.is_some();
    if all && (focused || has_filters) {
        return Err(ParseCmdError::Err("'--all' conflicts with other filtering flags".to_string()));
    }
    if focused && has_filters {
        return Err(ParseCmdError::Err("'--focused' conflicts with other filtering flags".to_string()));
    }
    if !all && !focused && monitors.is_empty() && workspaces.is_empty() {
        return Err(ParseCmdError::Err(
            "Mandatory option is not specified (--focused|--all|--monitor|--workspace)".to_string(),
        ));
    }
    if count && (format.is_some() || json) {
        return Err(ParseCmdError::Err("'--count' conflicts with '--format' and '--json'".to_string()));
    }

    let resolved_fmt = format.unwrap_or_else(|| {
        if json {
            "%{window-id} %{app-name} %{window-title}".to_string()
        } else {
            "%{window-id}%{right-padding} | %{app-name}%{right-padding} | %{window-title}".to_string()
        }
    });
    validate_format_string(&resolved_fmt, FormatScope::Window, json).map_err(ParseCmdError::Err)?;

    Ok(CmdArgs::ListWindows {
        all,
        focused,
        monitors,
        workspaces,
        pid,
        app_bundle_id,
        format: resolved_fmt,
        count,
        json,
    })
}

fn parse_list_workspaces(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut all = false;
    let mut focused = false;
    let mut visible = None;
    let mut empty = None;
    let mut monitors = Vec::new();
    let mut format = None;
    let mut count = false;
    let mut json = false;

    while let Some(tok) = c.next() {
        match tok {
            "--all" => {
                c.mark_flag("--all")?;
                all = true;
            }
            "--focused" => {
                c.mark_flag("--focused")?;
                focused = true;
            }
            "--visible" => {
                c.mark_flag("--visible")?;
                visible = Some(c.next_optional_no());
            }
            "--empty" => {
                c.mark_flag("--empty")?;
                empty = Some(c.next_optional_no());
            }
            "--monitor" => {
                c.mark_flag("--monitor")?;
                for v in c.collect_multi_values("--monitor")? {
                    monitors.push(parse_monitor_id_filter(v)?);
                }
            }
            "--format" => {
                c.mark_flag("--format")?;
                format = Some(c.next_value("--format")?.to_string());
            }
            "--count" => {
                c.mark_flag("--count")?;
                count = true;
            }
            "--json" => {
                c.mark_flag("--json")?;
                json = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'list-workspaces'"))),
        }
    }

    let has_filters = visible.is_some() || empty.is_some() || !monitors.is_empty();
    if all && (focused || has_filters) {
        return Err(ParseCmdError::Err("'--all' conflicts with other filtering flags".to_string()));
    }
    if focused && has_filters {
        return Err(ParseCmdError::Err("'--focused' conflicts with other filtering flags".to_string()));
    }
    if !all && !focused && monitors.is_empty() {
        return Err(ParseCmdError::Err(
            "Mandatory option is not specified (--all|--focused|--monitor)".to_string(),
        ));
    }
    if count && (format.is_some() || json) {
        return Err(ParseCmdError::Err("'--count' conflicts with '--format' and '--json'".to_string()));
    }

    let resolved_fmt = format.unwrap_or_else(|| "%{workspace}".to_string());
    validate_format_string(&resolved_fmt, FormatScope::Workspace, json).map_err(ParseCmdError::Err)?;

    Ok(CmdArgs::ListWorkspaces {
        all,
        focused,
        visible,
        empty,
        monitors,
        format: resolved_fmt,
        count,
        json,
    })
}

fn parse_macos_native_fullscreen(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut fail_if_noop = false;
    let mut window_id = None;
    let mut state = ToggleState::Toggle;
    let mut saw_state = false;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => {
                    return Err(ParseCmdError::Err(format!(
                        "Unknown flag '{other}' for 'macos-native-fullscreen'"
                    )))
                }
            }
        } else {
            if saw_state {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            saw_state = true;
            state = match tok {
                "on" => ToggleState::On,
                "off" => ToggleState::Off,
                other => return Err(ParseCmdError::Err(format!("Can't parse '{other}'. Possible values: (on|off)"))),
            };
        }
    }
    if fail_if_noop && state == ToggleState::Toggle {
        return Err(ParseCmdError::Err("'--fail-if-noop' requires explicit 'on' or 'off'".to_string()));
    }
    Ok(CmdArgs::MacosNativeFullscreen {
        state,
        fail_if_noop,
        window_id,
    })
}

fn parse_macos_native_minimize(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    while let Some(tok) = c.next() {
        match tok {
            "--window-id" => {
                c.mark_flag("--window-id")?;
                window_id = Some(c.next_window_id("--window-id")?);
            }
            other => {
                return Err(ParseCmdError::Err(format!(
                    "Unknown argument '{other}' for 'macos-native-minimize'"
                )))
            }
        }
    }
    Ok(CmdArgs::MacosNativeMinimize { window_id })
}

fn parse_mode(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut target = None;
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            return Err(ParseCmdError::Err(format!("Unknown flag '{tok}' for 'mode'")));
        }
        if target.is_some() {
            return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'mode'")));
        }
        target = Some(tok.to_string());
    }
    let target = target.ok_or_else(|| ParseCmdError::Err("Mandatory mode id is missing".to_string()))?;
    Ok(CmdArgs::Mode { target })
}

fn parse_move(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    let mut boundaries = MoveBoundaries::Workspace;
    let mut boundaries_action = MoveBoundariesAction::CreateImplicitContainer;
    let mut fail_if_fullscreen = false;
    let mut fail_if_macos_native_fullscreen = false;
    let mut direction = None;

    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                "--boundaries" => {
                    c.mark_flag("--boundaries")?;
                    boundaries = match c.next_value("--boundaries")? {
                        "workspace" => MoveBoundaries::Workspace,
                        "all-monitors-outer-frame" => MoveBoundaries::AllMonitorsOuterFrame,
                        v => return Err(ParseCmdError::Err(format!("Unknown --boundaries '{v}'"))),
                    };
                }
                "--boundaries-action" => {
                    c.mark_flag("--boundaries-action")?;
                    boundaries_action = match c.next_value("--boundaries-action")? {
                        "stop" => MoveBoundariesAction::Stop,
                        "fail" => MoveBoundariesAction::Fail,
                        "create-implicit-container" => MoveBoundariesAction::CreateImplicitContainer,
                        v => return Err(ParseCmdError::Err(format!("Unknown --boundaries-action '{v}'"))),
                    };
                }
                "--fail-if-fullscreen" => {
                    c.mark_flag("--fail-if-fullscreen")?;
                    fail_if_fullscreen = true;
                }
                "--fail-if-macos-native-fullscreen" => {
                    c.mark_flag("--fail-if-macos-native-fullscreen")?;
                    fail_if_macos_native_fullscreen = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'move'"))),
            }
        } else {
            if direction.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'move'")));
            }
            direction = Some(
                CardinalDirection::parse(tok)
                    .ok_or_else(|| ParseCmdError::Err(format!("Can't parse direction '{tok}'")))?,
            );
        }
    }

    let direction = direction.ok_or_else(|| ParseCmdError::Err("Mandatory direction is missing".to_string()))?;
    Ok(CmdArgs::Move {
        direction,
        window_id,
        boundaries,
        boundaries_action,
        fail_if_fullscreen,
        fail_if_macos_native_fullscreen,
    })
}

fn parse_move_mouse(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut fail_if_noop = false;
    let mut position = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'move-mouse'"))),
            }
        } else {
            if position.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}' for 'move-mouse'")));
            }
            position = Some(match tok {
                "monitor-lazy-center" => MousePosition::MonitorLazyCenter,
                "monitor-force-center" => MousePosition::MonitorForceCenter,
                "window-lazy-center" => MousePosition::WindowLazyCenter,
                "window-force-center" => MousePosition::WindowForceCenter,
                other => return Err(ParseCmdError::Err(format!("Unknown mouse position '{other}'"))),
            });
        }
    }
    let position = position.ok_or_else(|| ParseCmdError::Err("Mandatory mouse position is missing".to_string()))?;
    if fail_if_noop
        && !matches!(
            position,
            MousePosition::MonitorLazyCenter | MousePosition::WindowLazyCenter
        )
    {
        return Err(ParseCmdError::Err(
            "'--fail-if-noop' is only compatible with 'monitor-lazy-center' or 'window-lazy-center'".to_string(),
        ));
    }
    Ok(CmdArgs::MoveMouse { position, fail_if_noop })
}

fn parse_move_node_to_monitor(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut wrap_around = false;
    let mut window_id = None;
    let mut focus_follows_window = false;
    let mut fail_if_noop = false;
    let mut pos = Vec::new();
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                "--focus-follows-window" => {
                    c.mark_flag("--focus-follows-window")?;
                    focus_follows_window = true;
                }
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'move-node-to-monitor'"))),
            }
        } else {
            pos.push(tok);
        }
    }
    let target = parse_monitor_target_words(&pos, c.saw_double_dash)?;
    if wrap_around && matches!(target, MonitorTarget::Patterns(_)) {
        return Err(ParseCmdError::Err(
            "'--wrap-around' is incompatible with monitor patterns".to_string(),
        ));
    }
    if fail_if_noop && !matches!(target, MonitorTarget::Patterns(_)) {
        return Err(ParseCmdError::Err(
            "'--fail-if-noop' is only compatible with monitor patterns".to_string(),
        ));
    }
    Ok(CmdArgs::MoveNodeToMonitor {
        wrap_around,
        window_id,
        focus_follows_window,
        fail_if_noop,
        target,
    })
}

fn parse_workspace_target(tok: &str, saw_double_dash: bool) -> Result<WorkspaceTarget, ParseCmdError> {
    if !saw_double_dash {
        if let Some(np) = NextPrev::parse(tok) {
            return Ok(WorkspaceTarget::Relative(np));
        }
    }
    Ok(WorkspaceTarget::Direct(
        WorkspaceName::parse(tok).map_err(ParseCmdError::Err)?,
    ))
}

fn parse_move_node_to_workspace(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut wrap_around = false;
    let mut fail_if_noop = false;
    let mut window_id = None;
    let mut focus_follows_window = false;
    let mut explicit_stdin: Option<bool> = None;
    let mut target = None;

    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                "--focus-follows-window" => {
                    c.mark_flag("--focus-follows-window")?;
                    focus_follows_window = true;
                }
                "--stdin" => {
                    c.mark_flag("--stdin")?;
                    if explicit_stdin == Some(false) {
                        return Err(ParseCmdError::Err("'--stdin' conflicts with '--no-stdin'".to_string()));
                    }
                    explicit_stdin = Some(true);
                }
                "--no-stdin" => {
                    c.mark_flag("--no-stdin")?;
                    if explicit_stdin == Some(true) {
                        return Err(ParseCmdError::Err("'--no-stdin' conflicts with '--stdin'".to_string()));
                    }
                    explicit_stdin = Some(false);
                }
                other => {
                    return Err(ParseCmdError::Err(format!(
                        "Unknown flag '{other}' for 'move-node-to-workspace'"
                    )))
                }
            }
        } else {
            if target.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            target = Some(parse_workspace_target(tok, c.saw_double_dash)?);
        }
    }
    let target = target.ok_or_else(|| ParseCmdError::Err("Mandatory workspace target is missing".to_string()))?;
    match &target {
        WorkspaceTarget::Relative(_) => {
            if fail_if_noop || window_id.is_some() {
                return Err(ParseCmdError::Err(
                    "'--fail-if-noop' and '--window-id' are incompatible with 'next'/'prev'".to_string(),
                ));
            }
        }
        WorkspaceTarget::Direct(_) => {
            if wrap_around || explicit_stdin.is_some() {
                return Err(ParseCmdError::Err(
                    "'--wrap-around', '--stdin', and '--no-stdin' require 'next' or 'prev'".to_string(),
                ));
            }
        }
    }
    Ok(CmdArgs::MoveNodeToWorkspace {
        wrap_around,
        fail_if_noop,
        window_id,
        focus_follows_window,
        explicit_stdin,
        target,
    })
}

fn parse_move_workspace_to_monitor(rest: &[String], is_deprecated_alias: bool) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut wrap_around = false;
    let mut workspace = None;
    let mut pos = Vec::new();
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--workspace" => {
                    c.mark_flag("--workspace")?;
                    workspace = Some(c.next_workspace_name("--workspace")?);
                }
                other => {
                    return Err(ParseCmdError::Err(format!(
                        "Unknown flag '{other}' for 'move-workspace-to-monitor'"
                    )))
                }
            }
        } else {
            pos.push(tok);
        }
    }
    let target = parse_monitor_target_words(&pos, c.saw_double_dash)?;
    if !is_deprecated_alias && wrap_around && matches!(target, MonitorTarget::Patterns(_)) {
        return Err(ParseCmdError::Err(
            "'--wrap-around' is incompatible with monitor patterns".to_string(),
        ));
    }
    Ok(CmdArgs::MoveWorkspaceToMonitor {
        wrap_around,
        workspace,
        target,
    })
}

fn parse_reload_config(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut no_gui = false;
    let mut dry_run = false;
    let mut warnings_as_errors = false;
    while let Some(tok) = c.next() {
        match tok {
            "--no-gui" => {
                c.mark_flag("--no-gui")?;
                no_gui = true;
            }
            "--dry-run" => {
                c.mark_flag("--dry-run")?;
                dry_run = true;
            }
            "--warnings-as-errors" => {
                c.mark_flag("--warnings-as-errors")?;
                warnings_as_errors = true;
            }
            other => return Err(ParseCmdError::Err(format!("Unknown argument '{other}' for 'reload-config'"))),
        }
    }
    Ok(CmdArgs::ReloadConfig {
        no_gui,
        dry_run,
        warnings_as_errors,
    })
}

fn parse_resize(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, true);
    let mut window_id = None;
    let mut pos = Vec::new();
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'resize'"))),
            }
        } else {
            pos.push(tok);
        }
    }
    if pos.len() != 2 {
        return Err(ParseCmdError::Err(
            "'resize' requires <dimension> and <units> (e.g. 'resize smart +50')".to_string(),
        ));
    }
    let dimension = match pos[0] {
        "smart" => ResizeDimension::Smart,
        "smart-opposite" => ResizeDimension::SmartOpposite,
        "width" => ResizeDimension::Width,
        "height" => ResizeDimension::Height,
        other => {
            return Err(ParseCmdError::Err(format!(
                "Can't parse dimension '{other}'. Possible values: (smart|smart-opposite|width|height)"
            )))
        }
    };
    let units = if pos[1] == "cycle" {
        ResizeUnits::CyclePreset
    } else if let Some(n) = pos[1].strip_prefix('+') {
        ResizeUnits::Add(
            n.parse::<u32>()
                .map_err(|_| ParseCmdError::Err(format!("Can't parse units '{}'", pos[1])))?,
        )
    } else if let Some(n) = pos[1].strip_prefix('-') {
        ResizeUnits::Subtract(
            n.parse::<u32>()
                .map_err(|_| ParseCmdError::Err(format!("Can't parse units '{}'", pos[1])))?,
        )
    } else {
        ResizeUnits::Set(
            pos[1]
                .parse::<u32>()
                .map_err(|_| ParseCmdError::Err(format!("Can't parse units '{}'", pos[1])))?,
        )
    };
    Ok(CmdArgs::Resize {
        dimension,
        units,
        window_id,
    })
}

fn parse_run_callback(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut for_every_window = false;
    let mut window_id = None;
    let mut callback = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--for-every-window" => {
                    c.mark_flag("--for-every-window")?;
                    for_every_window = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'run-callback'"))),
            }
        } else {
            if callback.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            callback = Some(match tok {
                "on-window-detected" => CallbackKind::OnWindowDetected,
                "on-focus-changed" => CallbackKind::OnFocusChanged,
                "on-focused-monitor-changed" => CallbackKind::OnFocusedMonitorChanged,
                other => return Err(ParseCmdError::Err(format!("Unknown callback '{other}'"))),
            });
        }
    }
    let callback = callback.ok_or_else(|| ParseCmdError::Err("Mandatory callback name is missing".to_string()))?;
    if for_every_window && window_id.is_some() {
        return Err(ParseCmdError::Err(
            "'--for-every-window' conflicts with '--window-id'".to_string(),
        ));
    }
    if callback != CallbackKind::OnWindowDetected && (for_every_window || window_id.is_some()) {
        return Err(ParseCmdError::Err(
            "'--for-every-window' and '--window-id' are only allowed with 'on-window-detected'".to_string(),
        ));
    }
    Ok(CmdArgs::RunCallback {
        callback,
        for_every_window,
        window_id,
    })
}

fn parse_split(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut window_id = None;
    let mut split = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'split'"))),
            }
        } else {
            if split.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            split = Some(match tok {
                "horizontal" => SplitArg::Horizontal,
                "vertical" => SplitArg::Vertical,
                "opposite" => SplitArg::Opposite,
                other => {
                    return Err(ParseCmdError::Err(format!(
                        "Can't parse split '{other}'. Possible values: (horizontal|vertical|opposite)"
                    )))
                }
            });
        }
    }
    let split = split.ok_or_else(|| ParseCmdError::Err("Mandatory split argument is missing".to_string()))?;
    Ok(CmdArgs::Split { split, window_id })
}

fn parse_subscribe(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut all = false;
    let mut send_initial = true;
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--all" => {
                    c.mark_flag("--all")?;
                    all = true;
                }
                "--no-send-initial" => {
                    c.mark_flag("--no-send-initial")?;
                    send_initial = false;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'subscribe'"))),
            }
        } else {
            let ev = SubscribeEvent::parse(tok)
                .ok_or_else(|| ParseCmdError::Err(format!("Unknown event '{tok}'")))?;
            if !seen.insert(ev) {
                return Err(ParseCmdError::Err(format!("Duplicated event '{tok}'")));
            }
            events.push(ev);
        }
    }
    if all && !events.is_empty() {
        return Err(ParseCmdError::Err("'--all' conflicts with explicit event arguments".to_string()));
    }
    if all {
        events = SubscribeEvent::all();
    } else if events.is_empty() {
        return Err(ParseCmdError::Err("Specify '--all' or at least one event name".to_string()));
    }
    Ok(CmdArgs::Subscribe {
        events,
        send_initial,
    })
}

fn parse_summon_workspace(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut fail_if_noop = false;
    let mut workspace = None;
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'summon-workspace'"))),
            }
        } else {
            if workspace.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            workspace = Some(WorkspaceName::parse(tok).map_err(ParseCmdError::Err)?);
        }
    }
    let workspace = workspace.ok_or_else(|| ParseCmdError::Err("Mandatory workspace name is missing".to_string()))?;
    Ok(CmdArgs::SummonWorkspace {
        workspace,
        fail_if_noop,
    })
}

fn parse_swap(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut swap_focus = false;
    let mut wrap_around = false;
    let mut window_id = None;
    let mut direction = None;
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--swap-focus" => {
                    c.mark_flag("--swap-focus")?;
                    swap_focus = true;
                }
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--window-id" => {
                    c.mark_flag("--window-id")?;
                    window_id = Some(c.next_window_id("--window-id")?);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'swap'"))),
            }
        } else {
            if direction.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            direction = Some(
                FocusDirection::parse(tok)
                    .ok_or_else(|| ParseCmdError::Err(format!("Can't parse direction '{tok}'")))?,
            );
        }
    }
    let direction = direction.ok_or_else(|| ParseCmdError::Err("Mandatory direction is missing".to_string()))?;
    Ok(CmdArgs::Swap {
        direction,
        swap_focus,
        wrap_around,
        window_id,
    })
}

fn parse_test(rest: &[String], negated: bool) -> Result<CmdArgs, ParseCmdError> {
    if rest.len() != 3 {
        return Err(ParseCmdError::Err(
            "'test'/'test-not' requires exactly 3 arguments: <%{var}> (=|~=) <value>".to_string(),
        ));
    }
    let lhs_parts = parse_percent_interpolation(&rest[0]).map_err(ParseCmdError::Err)?;
    let lhs = match lhs_parts.as_slice() {
        [StringOrVar::Var(name)] => {
            let var = FormatVar::parse(name)
                .ok_or_else(|| ParseCmdError::Err(format!("Unknown interpolation variable '{name}'")))?;
            if var.is_plain() {
                return Err(ParseCmdError::Err(format!(
                    "Plain variable '{name}' is not allowed in 'test'"
                )));
            }
            var
        }
        _ => {
            return Err(ParseCmdError::Err(format!(
                "First argument of 'test' must be a single '%{{var}}', got '{}'",
                rest[0]
            )))
        }
    };
    let operator = match rest[1].as_str() {
        "=" => TestOperator::Equals,
        "~=" => TestOperator::RegexMatch,
        other => {
            return Err(ParseCmdError::Err(format!(
                "Unknown operator '{other}'. Possible values: (=|~=)"
            )))
        }
    };
    let rhs_parts = parse_percent_interpolation(&rest[2]).map_err(ParseCmdError::Err)?;
    if rhs_parts.iter().any(|p| matches!(p, StringOrVar::Var(_))) {
        return Err(ParseCmdError::Err(
            "Interpolation variables are not allowed in the right-hand side of 'test'".to_string(),
        ));
    }
    if operator == TestOperator::RegexMatch {
        crate::model::CaseInsensitiveRegex::new(&rest[2]).map_err(ParseCmdError::Err)?;
    }
    Ok(CmdArgs::Test {
        negated,
        lhs,
        operator,
        rhs: rest[2].clone(),
    })
}

fn parse_trigger_binding(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut mode = None;
    let mut binding = None;
    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--mode" => {
                    c.mark_flag("--mode")?;
                    mode = Some(c.next_value("--mode")?.to_string());
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'trigger-binding'"))),
            }
        } else {
            if binding.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            binding = Some(tok.to_string());
        }
    }
    let mode = mode.ok_or_else(|| ParseCmdError::Err("Mandatory '--mode' flag is missing".to_string()))?;
    let binding = binding.ok_or_else(|| ParseCmdError::Err("Mandatory binding argument is missing".to_string()))?;
    Ok(CmdArgs::TriggerBinding { mode, binding })
}

fn parse_volume(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut no_gui = false;
    let mut pos = Vec::new();
    while let Some(tok) = c.next() {
        if c.is_flag(tok) {
            match tok {
                "--no-gui" => {
                    c.mark_flag("--no-gui")?;
                    no_gui = true;
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'volume'"))),
            }
        } else {
            pos.push(tok);
        }
    }
    if pos.is_empty() {
        return Err(ParseCmdError::Err(
            "Mandatory volume action is missing (up|down|mute-toggle|mute-on|mute-off|set <0..100>)".to_string(),
        ));
    }
    let action = match pos[0] {
        "up" if pos.len() == 1 => VolumeAction::Up,
        "down" if pos.len() == 1 => VolumeAction::Down,
        "mute-toggle" if pos.len() == 1 => VolumeAction::MuteToggle,
        "mute-on" if pos.len() == 1 => VolumeAction::MuteOn,
        "mute-off" if pos.len() == 1 => VolumeAction::MuteOff,
        "set" => {
            if pos.len() != 2 {
                return Err(ParseCmdError::Err("'volume set' requires a value between 0 and 100".to_string()));
            }
            let val = pos[1]
                .parse::<u8>()
                .map_err(|_| ParseCmdError::Err(format!("Can't parse volume level '{}'", pos[1])))?;
            if val > 100 {
                return Err(ParseCmdError::Err("Volume level must be in range 0..=100".to_string()));
            }
            VolumeAction::Set(val)
        }
        other => return Err(ParseCmdError::Err(format!("Invalid volume action '{other}'"))),
    };
    Ok(CmdArgs::Volume { no_gui, action })
}

fn parse_workspace(rest: &[String]) -> Result<CmdArgs, ParseCmdError> {
    let mut c = Cursor::new(rest, false);
    let mut auto_back_and_forth = false;
    let mut wrap_around = false;
    let mut fail_if_noop = false;
    let mut explicit_stdin: Option<bool> = None;
    let mut target = None;

    while let Some(tok) = c.next() {
        if !c.saw_double_dash && tok == "--" {
            c.saw_double_dash = true;
            continue;
        }
        if c.is_flag(tok) {
            match tok {
                "--auto-back-and-forth" => {
                    c.mark_flag("--auto-back-and-forth")?;
                    auto_back_and_forth = true;
                }
                "--wrap-around" => {
                    c.mark_flag("--wrap-around")?;
                    wrap_around = true;
                }
                "--fail-if-noop" => {
                    c.mark_flag("--fail-if-noop")?;
                    fail_if_noop = true;
                }
                "--stdin" => {
                    c.mark_flag("--stdin")?;
                    if explicit_stdin == Some(false) {
                        return Err(ParseCmdError::Err("'--stdin' conflicts with '--no-stdin'".to_string()));
                    }
                    explicit_stdin = Some(true);
                }
                "--no-stdin" => {
                    c.mark_flag("--no-stdin")?;
                    if explicit_stdin == Some(true) {
                        return Err(ParseCmdError::Err("'--no-stdin' conflicts with '--stdin'".to_string()));
                    }
                    explicit_stdin = Some(false);
                }
                other => return Err(ParseCmdError::Err(format!("Unknown flag '{other}' for 'workspace'"))),
            }
        } else {
            if target.is_some() {
                return Err(ParseCmdError::Err(format!("Unexpected extra argument '{tok}'")));
            }
            target = Some(parse_workspace_target(tok, c.saw_double_dash)?);
        }
    }

    let target = target.ok_or_else(|| ParseCmdError::Err("Mandatory workspace target is missing".to_string()))?;
    match &target {
        WorkspaceTarget::Relative(_) => {
            if auto_back_and_forth || fail_if_noop {
                return Err(ParseCmdError::Err(
                    "'--auto-back-and-forth' and '--fail-if-noop' are incompatible with 'next'/'prev'".to_string(),
                ));
            }
        }
        WorkspaceTarget::Direct(_) => {
            if wrap_around || explicit_stdin.is_some() {
                return Err(ParseCmdError::Err(
                    "'--wrap-around', '--stdin', and '--no-stdin' require 'next' or 'prev'".to_string(),
                ));
            }
            if fail_if_noop && auto_back_and_forth {
                return Err(ParseCmdError::Err(
                    "'--fail-if-noop' is incompatible with '--auto-back-and-forth'".to_string(),
                ));
            }
        }
    }

    Ok(CmdArgs::Workspace {
        auto_back_and_forth,
        wrap_around,
        fail_if_noop,
        explicit_stdin,
        target,
    })
}
