use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StringOrVar {
    Literal(String),
    Var(String),
}

/// Parses `${VAR}` interpolation strings (used in `[exec.env-vars]`).
pub fn interpolate_env(raw: &str, vars: &IndexMap<String, String>) -> Result<String, String> {
    let parts = parse_interpolation(raw, '$')?;
    let mut out = String::new();
    for part in parts {
        match part {
            StringOrVar::Literal(s) => out.push_str(&s),
            StringOrVar::Var(name) => {
                let val = vars.get(&name).ok_or_else(|| {
                    format!("Env variable '{name}' isn't presented in AeroSpace.app environment variables, or not available for interpolation (because it is mutated)")
                })?;
                out.push_str(val);
            }
        }
    }
    Ok(out)
}

/// Parses `%{var}` interpolation strings (used in `--format`, `echo`, `test`, `test-not`).
pub fn parse_percent_interpolation(raw: &str) -> Result<Vec<StringOrVar>, String> {
    parse_interpolation(raw, '%')
}

fn parse_interpolation(raw: &str, sigil: char) -> Result<Vec<StringOrVar>, String> {
    let mut result = Vec::new();
    let mut buf = String::new();
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        if c == sigil {
            if chars.peek() == Some(&'{') {
                chars.next();
                if !buf.is_empty() {
                    result.push(StringOrVar::Literal(std::mem::take(&mut buf)));
                }
                let mut var_name = String::new();
                let mut closed = false;
                for vc in chars.by_ref() {
                    if vc == '}' {
                        closed = true;
                        break;
                    }
                    if vc == '{' {
                        return Err(format!("Unbalanced curly braces in '{raw}'"));
                    }
                    if vc == sigil {
                        return Err(format!("Unexpected '{sigil}' inside '{sigil}{{...}}' in '{raw}'"));
                    }
                    var_name.push(vc);
                }
                if !closed {
                    return Err(format!("Unclosed '{sigil}{{' in '{raw}'"));
                }
                result.push(StringOrVar::Var(var_name));
            } else {
                buf.push(c);
            }
        } else {
            buf.push(c);
        }
    }
    if !buf.is_empty() {
        result.push(StringOrVar::Literal(buf));
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatScope {
    Window,
    Workspace,
    Monitor,
    App,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatVar {
    // Window
    WindowId,
    WindowIdNative,
    WindowIsFullscreen,
    WindowTitle,
    WindowLayout,
    WindowParentContainerLayout,
    // Workspace
    Workspace,
    WorkspaceIsFocused,
    WorkspaceIsVisible,
    WorkspaceRootContainerLayout,
    // App
    AppBundleId,
    AppName,
    AppPid,
    AppExecPath,
    AppBundlePath,
    // Monitor
    MonitorId,
    MonitorAppkitNsscreenScreensId,
    MonitorName,
    MonitorIsMain,
    // Plain
    RightPadding,
    Newline,
    Tab,
}

impl FormatVar {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "window-id" => Self::WindowId,
            "window-id-native" => Self::WindowIdNative,
            "window-is-fullscreen" => Self::WindowIsFullscreen,
            "window-title" => Self::WindowTitle,
            "window-layout" => Self::WindowLayout,
            "window-parent-container-layout" => Self::WindowParentContainerLayout,
            "workspace" => Self::Workspace,
            "workspace-is-focused" => Self::WorkspaceIsFocused,
            "workspace-is-visible" => Self::WorkspaceIsVisible,
            "workspace-root-container-layout" => Self::WorkspaceRootContainerLayout,
            "app-bundle-id" => Self::AppBundleId,
            "app-name" => Self::AppName,
            "app-pid" => Self::AppPid,
            "app-exec-path" => Self::AppExecPath,
            "app-bundle-path" => Self::AppBundlePath,
            "monitor-id" => Self::MonitorId,
            "monitor-appkit-nsscreen-screens-id" => Self::MonitorAppkitNsscreenScreensId,
            "monitor-name" => Self::MonitorName,
            "monitor-is-main" => Self::MonitorIsMain,
            "right-padding" => Self::RightPadding,
            "newline" => Self::Newline,
            "tab" => Self::Tab,
            _ => return None,
        })
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WindowId => "window-id",
            Self::WindowIdNative => "window-id-native",
            Self::WindowIsFullscreen => "window-is-fullscreen",
            Self::WindowTitle => "window-title",
            Self::WindowLayout => "window-layout",
            Self::WindowParentContainerLayout => "window-parent-container-layout",
            Self::Workspace => "workspace",
            Self::WorkspaceIsFocused => "workspace-is-focused",
            Self::WorkspaceIsVisible => "workspace-is-visible",
            Self::WorkspaceRootContainerLayout => "workspace-root-container-layout",
            Self::AppBundleId => "app-bundle-id",
            Self::AppName => "app-name",
            Self::AppPid => "app-pid",
            Self::AppExecPath => "app-exec-path",
            Self::AppBundlePath => "app-bundle-path",
            Self::MonitorId => "monitor-id",
            Self::MonitorAppkitNsscreenScreensId => "monitor-appkit-nsscreen-screens-id",
            Self::MonitorName => "monitor-name",
            Self::MonitorIsMain => "monitor-is-main",
            Self::RightPadding => "right-padding",
            Self::Newline => "newline",
            Self::Tab => "tab",
        }
    }

    pub fn is_plain(&self) -> bool {
        matches!(self, Self::RightPadding | Self::Newline | Self::Tab)
    }

    pub fn allowed_in(&self, scope: FormatScope) -> bool {
        if self.is_plain() {
            return true;
        }
        match scope {
            FormatScope::Window => true,
            FormatScope::Workspace => matches!(
                self,
                Self::Workspace
                    | Self::WorkspaceIsFocused
                    | Self::WorkspaceIsVisible
                    | Self::WorkspaceRootContainerLayout
                    | Self::MonitorId
                    | Self::MonitorAppkitNsscreenScreensId
                    | Self::MonitorName
                    | Self::MonitorIsMain
            ),
            FormatScope::Monitor => matches!(
                self,
                Self::MonitorId
                    | Self::MonitorAppkitNsscreenScreensId
                    | Self::MonitorName
                    | Self::MonitorIsMain
            ),
            FormatScope::App => matches!(
                self,
                Self::AppBundleId
                    | Self::AppName
                    | Self::AppPid
                    | Self::AppExecPath
                    | Self::AppBundlePath
            ),
        }
    }
}

pub fn validate_format_string(raw: &str, scope: FormatScope, for_json: bool) -> Result<Vec<StringOrVar>, String> {
    let parts = parse_percent_interpolation(raw)?;
    for part in &parts {
        match part {
            StringOrVar::Literal(lit) => {
                if for_json && !lit.chars().all(|c| c == ' ') {
                    return Err(format!("Only interpolation variables and spaces are allowed in '--format' when '--json' is used. Found: '{lit}'"));
                }
            }
            StringOrVar::Var(name) => {
                let var = FormatVar::parse(name)
                    .ok_or_else(|| format!("Unknown interpolation variable '{name}'"))?;
                if !var.allowed_in(scope) {
                    return Err(format!("Interpolation variable '{name}' is not allowed in this command"));
                }
                if for_json && var == FormatVar::RightPadding {
                    return Err("'%{right-padding}' is not allowed when '--json' is used".to_string());
                }
            }
        }
    }
    Ok(parts)
}

/// Applies `%{right-padding}` column alignment across rows (matching upstream `format.swift`).
pub fn align_rows_with_right_padding(rows: &[Vec<String>]) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }
    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut max_widths = vec![0usize; col_count];
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i + 1 < col_count {
                max_widths[i] = max_widths[i].max(cell.chars().count());
            }
        }
    }
    rows.iter()
        .map(|row| {
            let mut line = String::new();
            for (i, cell) in row.iter().enumerate() {
                line.push_str(cell);
                if i + 1 < row.len() {
                    let pad = max_widths[i].saturating_sub(cell.chars().count());
                    for _ in 0..pad {
                        line.push(' ');
                    }
                }
            }
            line
        })
        .collect()
}
