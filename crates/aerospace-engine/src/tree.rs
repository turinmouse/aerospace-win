use aerospace_core::config::Config;
use aerospace_core::model::{
    compare_logical, DefaultContainerOrientation, Layout, MonitorInfo, Orientation, Point, Rect,
    WindowId,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContainerParent {
    WorkspaceRoot(String),
    Container(ContainerId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TilingChild {
    Container(ContainerId),
    Window(WindowId),
}

#[derive(Debug, Clone)]
pub struct TilingContainer {
    pub id: ContainerId,
    pub parent: ContainerParent,
    pub layout: Layout,
    pub orientation: Orientation,
    pub children: Vec<TilingChild>,
    pub weights: IndexMap<TilingChild, f64>,
    pub mru_child: Option<TilingChild>,
    /// Current viewport scroll offset along `orientation` in physical pixels (used by `Layout::Niri`).
    pub scroll_offset: f64,
    /// Becomes `true` after the first Niri layout pass so only subsequent viewport shifts animate.
    pub niri_scroll_initialized: bool,
    /// Per-child column width fraction (`0.15..=1.0`) in `Layout::Niri`.
    pub niri_fractions: IndexMap<TilingChild, f64>,
}

impl TilingContainer {
    pub fn new(
        id: ContainerId,
        parent: ContainerParent,
        layout: Layout,
        orientation: Orientation,
    ) -> Self {
        Self {
            id,
            parent,
            layout,
            orientation,
            children: Vec::new(),
            weights: IndexMap::new(),
            mru_child: None,
            scroll_offset: 0.0,
            niri_scroll_initialized: false,
            niri_fractions: IndexMap::new(),
        }
    }

    pub fn avg_weight(&self) -> f64 {
        if self.children.is_empty() {
            return 1.0;
        }
        let sum: f64 = self
            .children
            .iter()
            .map(|c| self.weights.get(c).copied().unwrap_or(1.0))
            .sum();
        let avg = sum / self.children.len() as f64;
        if avg > 0.0 { avg } else { 1.0 }
    }

    pub fn insert_child(&mut self, child: TilingChild, index: Option<usize>, weight: Option<f64>) {
        let w = weight.unwrap_or_else(|| self.avg_weight());
        self.children.retain(|c| c != &child);
        match index {
            Some(i) if i <= self.children.len() => self.children.insert(i, child),
            _ => self.children.push(child),
        }
        self.weights.insert(child, w);
        self.mru_child = Some(child);
    }

    pub fn remove_child(&mut self, child: TilingChild) -> Option<(usize, f64)> {
        let pos = self.children.iter().position(|c| c == &child)?;
        self.children.remove(pos);
        let w = self.weights.shift_remove(&child).unwrap_or(1.0);
        self.niri_fractions.shift_remove(&child);
        if self.mru_child == Some(child) {
            self.mru_child = self.children.last().copied();
        }
        Some((pos, w))
    }

    pub fn child_index(&self, child: TilingChild) -> Option<usize> {
        self.children.iter().position(|c| c == &child)
    }

    pub fn effective_mru_child(&self) -> Option<TilingChild> {
        if let Some(mru) = self.mru_child {
            if self.children.contains(&mru) {
                return Some(mru);
            }
        }
        self.children.first().copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrevPlacement {
    Tiled,
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowPlacement {
    Tiled(ContainerId),
    Floating,
    Minimized(PrevPlacement),
}

#[derive(Debug, Clone)]
pub struct WindowSnapshot {
    pub id: WindowId,
    pub title: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub app_pid: i32,
    pub app_exec_path: String,
    pub rect: Rect,
    pub is_minimized: bool,
    pub is_floating_heuristic: bool,
}

#[derive(Debug, Clone)]
pub struct WindowRecord {
    pub id: WindowId,
    pub title: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub app_pid: i32,
    pub app_exec_path: String,
    pub workspace: String,
    pub placement: WindowPlacement,
    pub is_fullscreen: bool,
    pub no_outer_gaps_in_fullscreen: bool,
    pub floating_rect: Option<Rect>,
    pub last_applied_physical_rect: Option<Rect>,
    pub last_applied_virtual_rect: Option<Rect>,
    pub is_hidden: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceState {
    pub name: String,
    pub monitor_id: usize,
    pub root_container: ContainerId,
    pub floating_windows: Vec<WindowId>,
    pub mru_window: Option<WindowId>,
}

#[derive(Debug, Clone)]
pub struct MonitorSlot {
    pub info: MonitorInfo,
    pub visible_workspace: String,
    pub prev_visible_workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusState {
    pub window_id: Option<WindowId>,
    pub workspace: String,
    pub monitor_id: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WmEvent {
    #[serde(rename = "_event")]
    pub event: String,
    #[serde(rename = "windowId", skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(rename = "prevWorkspace", skip_serializing_if = "Option::is_none")]
    pub prev_workspace: Option<String>,
    #[serde(rename = "monitorId", skip_serializing_if = "Option::is_none")]
    pub monitor_id: Option<usize>,
    #[serde(rename = "appBundleId", skip_serializing_if = "Option::is_none")]
    pub app_bundle_id: Option<String>,
    #[serde(rename = "appName", skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollMove {
    pub window_id: WindowId,
    pub from: Rect,
    pub to: Rect,
    pub show_first: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEffect {
    SetWindowRect { window_id: WindowId, rect: Rect },
    AnimateScroll {
        viewport: Rect,
        moves: Vec<ScrollMove>,
        hide_after: Vec<WindowId>,
        duration_ms: u32,
    },
    ShowWindow { window_id: WindowId },
    HideWindow { window_id: WindowId },
    FocusWindow { window_id: WindowId },
    FocusEmptyWorkspace,
    CloseWindow { window_id: WindowId, quit_if_last: bool },
    MoveMouse { from: Point, to: Point },
    ExecProcess { program: String, args: Vec<String>, env: IndexMap<String, String> },
    ExecShell { script: String, env: IndexMap<String, String> },
    SetVolume { action: aerospace_core::command::VolumeAction, no_gui: bool },
    SetStartAtLogin(bool),
    EmitEvent(WmEvent),
    TrayStateChanged { mode: String, enabled: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingFocusCallback {
    OnFocusChanged,
    OnFocusedMonitorChanged,
}

pub struct WmState {
    pub config: Config,
    pub config_path: Option<String>,
    pub enabled: bool,
    pub active_mode: String,
    pub monitors: Vec<MonitorSlot>,
    pub workspaces: IndexMap<String, WorkspaceState>,
    pub containers: IndexMap<ContainerId, TilingContainer>,
    pub windows: IndexMap<WindowId, WindowRecord>,
    pub focus: FocusState,
    pub prev_focus: Option<FocusState>,
    pub prev_workspace: Option<String>,
    pub mouse_position: Point,
    pub next_detected_window_floating: Option<bool>,
    pub pending_effects: Vec<PlatformEffect>,
    pub pending_focus_callbacks: Vec<PendingFocusCallback>,
    next_container_id: u64,
    pub in_callback: bool,
}

impl WmState {
    pub fn new(config: Config, config_path: Option<String>, mut raw_monitors: Vec<MonitorInfo>) -> Self {
        if raw_monitors.is_empty() {
            raw_monitors.push(MonitorInfo {
                id: 1,
                name: "Primary".to_string(),
                rect: Rect::new(0.0, 0.0, 1920.0, 1080.0),
                visible_rect: Rect::new(0.0, 0.0, 1920.0, 1040.0),
                is_main: true,
            });
        }
        sort_and_number_monitors(&mut raw_monitors);

        let mut state = Self {
            config,
            config_path,
            enabled: true,
            active_mode: "main".to_string(),
            monitors: Vec::new(),
            workspaces: IndexMap::new(),
            containers: IndexMap::new(),
            windows: IndexMap::new(),
            focus: FocusState {
                window_id: None,
                workspace: "1".to_string(),
                monitor_id: 1,
            },
            prev_focus: None,
            prev_workspace: None,
            mouse_position: raw_monitors[0].visible_rect.center(),
            next_detected_window_floating: None,
            pending_effects: Vec::new(),
            pending_focus_callbacks: Vec::new(),
            next_container_id: 1,
            in_callback: false,
        };

        // Assign initial visible workspace per monitor.
        let mut used_names = HashSet::new();
        for (idx, mon) in raw_monitors.into_iter().enumerate() {
            let ws_name = state
                .config
                .persistent_workspaces
                .get_index(idx)
                .cloned()
                .unwrap_or_else(|| (idx + 1).to_string());
            used_names.insert(ws_name.clone());
            let mon_id = mon.id;
            state.monitors.push(MonitorSlot {
                info: mon,
                visible_workspace: ws_name.clone(),
                prev_visible_workspace: None,
            });
            state.ensure_workspace(&ws_name, Some(mon_id));
        }

        let main_mon = state
            .monitors
            .iter()
            .find(|m| m.info.is_main)
            .or_else(|| state.monitors.first())
            .unwrap();
        state.focus = FocusState {
            window_id: None,
            workspace: main_mon.visible_workspace.clone(),
            monitor_id: main_mon.info.id,
        };

        state.refresh_model();
        state
    }

    pub fn alloc_container(
        &mut self,
        parent: ContainerParent,
        layout: Layout,
        orientation: Orientation,
    ) -> ContainerId {
        let id = ContainerId(self.next_container_id);
        self.next_container_id += 1;
        self.containers
            .insert(id, TilingContainer::new(id, parent, layout, orientation));
        id
    }

    pub fn monitor_infos(&self) -> Vec<MonitorInfo> {
        self.monitors.iter().map(|m| m.info.clone()).collect()
    }

    pub fn monitor_slot(&self, monitor_id: usize) -> Option<&MonitorSlot> {
        self.monitors.iter().find(|m| m.info.id == monitor_id)
    }

    pub fn monitor_slot_mut(&mut self, monitor_id: usize) -> Option<&mut MonitorSlot> {
        self.monitors.iter_mut().find(|m| m.info.id == monitor_id)
    }

    pub fn main_monitor_id(&self) -> usize {
        self.monitors
            .iter()
            .find(|m| m.info.is_main)
            .or_else(|| self.monitors.first())
            .map(|m| m.info.id)
            .unwrap_or(1)
    }

    pub fn force_assigned_monitor_id(&self, ws_name: &str) -> Option<usize> {
        let descs = self.config.workspace_to_monitor_force_assignment.get(ws_name)?;
        let infos = self.monitor_infos();
        for desc in descs {
            if let Some(m) = MonitorInfo::resolve_description(desc, &infos) {
                return Some(m.id);
            }
        }
        None
    }

    pub fn default_orientation_for_monitor(&self, monitor_id: usize) -> Orientation {
        match self.config.default_root_container_orientation {
            DefaultContainerOrientation::Horizontal => Orientation::Horizontal,
            DefaultContainerOrientation::Vertical => Orientation::Vertical,
            DefaultContainerOrientation::Auto => self
                .monitor_slot(monitor_id)
                .map(|m| m.info.visible_rect.orientation())
                .unwrap_or(Orientation::Horizontal),
        }
    }

    pub fn ensure_workspace(&mut self, name: &str, preferred_monitor: Option<usize>) -> String {
        if self.workspaces.contains_key(name) {
            return name.to_string();
        }
        let mon_id = self
            .force_assigned_monitor_id(name)
            .or(preferred_monitor)
            .unwrap_or_else(|| self.main_monitor_id());
        let orientation = self.default_orientation_for_monitor(mon_id);
        let root_id = self.alloc_container(
            ContainerParent::WorkspaceRoot(name.to_string()),
            self.config.default_root_container_layout,
            orientation,
        );
        self.workspaces.insert(
            name.to_string(),
            WorkspaceState {
                name: name.to_string(),
                monitor_id: mon_id,
                root_container: root_id,
                floating_windows: Vec::new(),
                mru_window: None,
            },
        );
        name.to_string()
    }

    /// A workspace is unheld when it is not force-assigned to a monitor, not currently visible
    /// on any monitor, and contains no non-minimized windows.
    pub fn is_workspace_unheld(&self, name: &str) -> bool {
        self.force_assigned_monitor_id(name).is_none()
            && !self.is_workspace_visible(name)
            && self.is_workspace_empty(name)
    }

    /// Ensures `name` exists and, if it is not held by another monitor (neither force-assigned,
    /// nor currently visible on a monitor, nor non-empty), binds it to `preferred_monitor`.
    pub fn ensure_workspace_on_monitor(&mut self, name: &str, preferred_monitor: usize) {
        self.ensure_workspace(name, Some(preferred_monitor));
        if self.is_workspace_unheld(name) {
            if let Some(ws) = self.workspaces.get_mut(name) {
                ws.monitor_id = preferred_monitor;
            }
        }
    }

    pub fn is_workspace_visible(&self, ws_name: &str) -> bool {
        self.monitors.iter().any(|m| m.visible_workspace == ws_name)
    }

    pub fn is_workspace_empty(&self, ws_name: &str) -> bool {
        !self.windows.values().any(|w| {
            w.workspace == ws_name && !matches!(w.placement, WindowPlacement::Minimized(_))
        })
    }

    pub fn workspace_tiled_windows_dfs(&self, ws_name: &str) -> Vec<WindowId> {
        let Some(ws) = self.workspaces.get(ws_name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.collect_dfs(ws.root_container, &mut out);
        out
    }

    pub fn collect_dfs(&self, container_id: ContainerId, out: &mut Vec<WindowId>) {
        if let Some(c) = self.containers.get(&container_id) {
            for &child in &c.children {
                match child {
                    TilingChild::Window(wid) => out.push(wid),
                    TilingChild::Container(cid) => self.collect_dfs(cid, out),
                }
            }
        }
    }

    pub fn workspace_all_windows(&self, ws_name: &str) -> Vec<WindowId> {
        let mut out = self.workspace_tiled_windows_dfs(ws_name);
        if let Some(ws) = self.workspaces.get(ws_name) {
            out.extend(ws.floating_windows.iter().copied());
        }
        out
    }

    pub fn most_recent_window_in_container(&self, container_id: ContainerId) -> Option<WindowId> {
        let c = self.containers.get(&container_id)?;
        if let Some(mru) = c.effective_mru_child() {
            match mru {
                TilingChild::Window(wid) => return Some(wid),
                TilingChild::Container(cid) => {
                    if let Some(found) = self.most_recent_window_in_container(cid) {
                        return Some(found);
                    }
                }
            }
        }
        for &child in &c.children {
            match child {
                TilingChild::Window(wid) => return Some(wid),
                TilingChild::Container(cid) => {
                    if let Some(found) = self.most_recent_window_in_container(cid) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    pub fn most_recent_window_in_workspace(&self, ws_name: &str) -> Option<WindowId> {
        let ws = self.workspaces.get(ws_name)?;
        if let Some(wid) = ws.mru_window {
            if let Some(w) = self.windows.get(&wid) {
                if w.workspace == ws_name && !matches!(w.placement, WindowPlacement::Minimized(_)) {
                    return Some(wid);
                }
            }
        }
        self.most_recent_window_in_container(ws.root_container)
            .or_else(|| ws.floating_windows.last().copied())
    }

    pub fn mark_window_mru(&mut self, window_id: WindowId) {
        let Some(w) = self.windows.get(&window_id) else {
            return;
        };
        let ws_name = w.workspace.clone();
        let placement = w.placement;
        if let Some(ws) = self.workspaces.get_mut(&ws_name) {
            ws.mru_window = Some(window_id);
        }
        if let WindowPlacement::Tiled(mut cid) = placement {
            let mut child = TilingChild::Window(window_id);
            while let Some(c) = self.containers.get_mut(&cid) {
                if c.children.contains(&child) {
                    c.mru_child = Some(child);
                }
                match c.parent {
                    ContainerParent::Container(parent_id) => {
                        child = TilingChild::Container(cid);
                        cid = parent_id;
                    }
                    ContainerParent::WorkspaceRoot(_) => break,
                }
            }
        }
    }

    pub fn set_visible_workspace(&mut self, monitor_id: usize, ws_name: &str) -> Result<(), String> {
        if let Some(forced) = self.force_assigned_monitor_id(ws_name) {
            if forced != monitor_id {
                return Err(format!(
                    "Workspace '{ws_name}' is force-assigned to monitor {forced}, cannot move to monitor {monitor_id}"
                ));
            }
        }
        self.ensure_workspace(ws_name, Some(monitor_id));
        let old_monitor = self.workspaces[ws_name].monitor_id;
        let was_visible_on_old = self
            .monitor_slot(old_monitor)
            .map(|m| m.visible_workspace == ws_name)
            .unwrap_or(false);

        if let Some(ws) = self.workspaces.get_mut(ws_name) {
            ws.monitor_id = monitor_id;
        }
        if let Some(mon) = self.monitor_slot_mut(monitor_id) {
            if mon.visible_workspace != ws_name {
                mon.prev_visible_workspace = Some(mon.visible_workspace.clone());
                mon.visible_workspace = ws_name.to_string();
            }
        }

        if old_monitor != monitor_id && was_visible_on_old {
            let stub = self.pick_stub_workspace(old_monitor, ws_name);
            self.ensure_workspace(&stub, Some(old_monitor));
            if let Some(ws) = self.workspaces.get_mut(&stub) {
                ws.monitor_id = old_monitor;
            }
            if let Some(old_mon) = self.monitor_slot_mut(old_monitor) {
                old_mon.prev_visible_workspace = Some(ws_name.to_string());
                old_mon.visible_workspace = stub;
            }
        }
        Ok(())
    }

    pub fn pick_stub_workspace(&self, monitor_id: usize, exclude: &str) -> String {
        if let Some(mon) = self.monitor_slot(monitor_id) {
            if let Some(ref prev) = mon.prev_visible_workspace {
                if prev != exclude
                    && !self.is_workspace_visible(prev)
                    && !self.is_workspace_empty(prev)
                    && self
                        .workspaces
                        .get(prev)
                        .map(|w| w.monitor_id == monitor_id)
                        .unwrap_or(false)
                    && self.force_assigned_monitor_id(prev).is_none()
                {
                    return prev.clone();
                }
            }
        }
        // 1. Prefer non-empty invisible workspaces already on this monitor (upstream AeroSpace).
        let mut non_empty: Vec<&str> = self
            .workspaces
            .values()
            .filter(|w| {
                w.monitor_id == monitor_id
                    && w.name != exclude
                    && !self.is_workspace_visible(&w.name)
                    && !self.is_workspace_empty(&w.name)
            })
            .map(|w| w.name.as_str())
            .collect();
        non_empty.sort_by(|a, b| compare_logical(a, b));
        if let Some(first) = non_empty.first() {
            return (*first).to_string();
        }
        // 2. Otherwise pick an unheld workspace (any empty invisible non-force-assigned workspace).
        let mut unheld: Vec<&str> = self
            .workspaces
            .values()
            .filter(|w| w.name != exclude && self.is_workspace_unheld(&w.name))
            .map(|w| w.name.as_str())
            .collect();
        unheld.sort_by(|a, b| compare_logical(a, b));
        if let Some(first) = unheld.first() {
            return (*first).to_string();
        }
        for n in 1..1000 {
            let s = n.to_string();
            if s != exclude
                && !self.is_workspace_visible(&s)
                && self.force_assigned_monitor_id(&s).is_none()
                && self.is_workspace_empty(&s)
            {
                return s;
            }
        }
        "stub".to_string()
    }

    pub fn set_focus(&mut self, workspace: String, window_id: Option<WindowId>) {
        self.set_focus_inner(workspace, window_id, true);
    }

    /// Syncs focus state in response to an OS-initiated foreground change without echoing
    /// `PlatformEffect::FocusWindow` back to Windows (which would create a feedback loop).
    pub fn sync_os_focus(&mut self, workspace: String, window_id: WindowId) {
        self.set_focus_inner(workspace, Some(window_id), false);
    }

    fn set_focus_inner(&mut self, workspace: String, window_id: Option<WindowId>, emit_os_focus: bool) {
        let prev_focus = self.focus.clone();
        let prev_ws = prev_focus.workspace.clone();
        let prev_mon = prev_focus.monitor_id;

        self.ensure_workspace_on_monitor(&workspace, prev_mon);
        let mon_id = self.workspaces[&workspace].monitor_id;
        let _ = self.set_visible_workspace(mon_id, &workspace);

        let resolved_win = window_id
            .filter(|wid| {
                self.windows
                    .get(wid)
                    .map(|w| w.workspace == workspace && !matches!(w.placement, WindowPlacement::Minimized(_)))
                    .unwrap_or(false)
            })
            .or_else(|| self.most_recent_window_in_workspace(&workspace));

        if let Some(wid) = resolved_win {
            self.mark_window_mru(wid);
        }

        let new_focus = FocusState {
            window_id: resolved_win,
            workspace: workspace.clone(),
            monitor_id: mon_id,
        };

        if new_focus != prev_focus {
            self.prev_focus = Some(prev_focus.clone());
        }
        if workspace != prev_ws {
            self.prev_workspace = Some(prev_ws.clone());
        }
        self.focus = new_focus.clone();

        if emit_os_focus {
            if let Some(wid) = resolved_win {
                self.pending_effects.push(PlatformEffect::FocusWindow { window_id: wid });
            } else {
                self.pending_effects.push(PlatformEffect::FocusEmptyWorkspace);
            }
        }

        // Emit events and trigger focus callbacks (guarded against recursion).
        if new_focus != prev_focus {
            let (app_bundle_id, app_name) = resolved_win
                .and_then(|wid| self.windows.get(&wid))
                .map(|w| (Some(w.app_bundle_id.clone()), Some(w.app_name.clone())))
                .unwrap_or((None, None));
            self.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
                event: "focus-changed".to_string(),
                window_id: resolved_win.map(|w| w.0),
                workspace: Some(workspace.clone()),
                prev_workspace: None,
                monitor_id: Some(mon_id),
                app_bundle_id,
                app_name,
                mode: None,
                binding: None,
            }));
        }
        if workspace != prev_ws {
            self.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
                event: "focused-workspace-changed".to_string(),
                window_id: None,
                workspace: Some(workspace.clone()),
                prev_workspace: Some(prev_ws.clone()),
                monitor_id: Some(mon_id),
                app_bundle_id: None,
                app_name: None,
                mode: None,
                binding: None,
            }));
            if !self.config.exec_on_workspace_change.is_empty() {
                let mut env = self.config.exec_config.env_variables.clone();
                env.insert("AEROSPACE_FOCUSED_WORKSPACE".to_string(), workspace.clone());
                env.insert("AEROSPACE_PREV_WORKSPACE".to_string(), prev_ws.clone());
                if let Some(wid) = resolved_win {
                    env.insert("AEROSPACE_WINDOW_ID".to_string(), wid.0.to_string());
                } else {
                    env.insert("AEROSPACE_WORKSPACE".to_string(), workspace.clone());
                }
                self.pending_effects.push(PlatformEffect::ExecProcess {
                    program: self.config.exec_on_workspace_change[0].clone(),
                    args: self.config.exec_on_workspace_change[1..].to_vec(),
                    env,
                });
            }
        }
        if mon_id != prev_mon {
            self.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
                event: "focused-monitor-changed".to_string(),
                window_id: None,
                workspace: Some(workspace.clone()),
                prev_workspace: None,
                monitor_id: Some(mon_id),
                app_bundle_id: None,
                app_name: None,
                mode: None,
                binding: None,
            }));
        }

        if !self.in_callback {
            if new_focus != prev_focus
                && !self.config.on_focus_changed.is_empty()
                && !self
                    .pending_focus_callbacks
                    .contains(&PendingFocusCallback::OnFocusChanged)
            {
                self.pending_focus_callbacks
                    .push(PendingFocusCallback::OnFocusChanged);
            }
            if mon_id != prev_mon
                && !self.config.on_focused_monitor_changed.is_empty()
                && !self
                    .pending_focus_callbacks
                    .contains(&PendingFocusCallback::OnFocusedMonitorChanged)
            {
                self.pending_focus_callbacks
                    .push(PendingFocusCallback::OnFocusedMonitorChanged);
            }
        }
    }

    pub fn add_window(&mut self, snap: WindowSnapshot, is_startup: bool) -> bool {
        if self.windows.contains_key(&snap.id) {
            return false;
        }
        let target_ws = self.focus.workspace.clone();
        self.ensure_workspace(&target_ws, None);

        let should_float = self
            .next_detected_window_floating
            .take()
            .unwrap_or(snap.is_floating_heuristic);

        let placement = if snap.is_minimized {
            WindowPlacement::Minimized(if should_float {
                PrevPlacement::Floating
            } else {
                PrevPlacement::Tiled
            })
        } else if should_float {
            self.workspaces
                .get_mut(&target_ws)
                .unwrap()
                .floating_windows
                .push(snap.id);
            WindowPlacement::Floating
        } else {
            let root_id = self.workspaces[&target_ws].root_container;
            let root_is_niri = self
                .containers
                .get(&root_id)
                .is_some_and(|c| c.layout == Layout::Niri);
            if root_is_niri {
                // In Niri mode, new windows always open as a new column immediately to the right
                // of the focused column (never crammed into a vertical stack).
                let insert_idx = self.focus.window_id.and_then(|fid| {
                    let focused_root_child = self.ancestor_direct_child_of(fid, root_id)?;
                    self.containers
                        .get(&root_id)
                        .and_then(|c| c.child_index(focused_root_child))
                        .map(|idx| idx + 1)
                });
                self.containers
                    .get_mut(&root_id)
                    .unwrap()
                    .insert_child(TilingChild::Window(snap.id), insert_idx, None);
                WindowPlacement::Tiled(root_id)
            } else {
                // Insert alongside focused tiled window if in same workspace, else root.
                let target_container = self
                    .focus
                    .window_id
                    .and_then(|fid| self.windows.get(&fid))
                    .filter(|fw| fw.workspace == target_ws)
                    .and_then(|fw| match fw.placement {
                        WindowPlacement::Tiled(cid) => Some(cid),
                        _ => None,
                    })
                    .unwrap_or(root_id);
                self.containers
                    .get_mut(&target_container)
                    .unwrap()
                    .insert_child(TilingChild::Window(snap.id), None, None);
                WindowPlacement::Tiled(target_container)
            }
        };

        self.windows.insert(
            snap.id,
            WindowRecord {
                id: snap.id,
                title: snap.title.clone(),
                app_bundle_id: snap.app_bundle_id.clone(),
                app_name: snap.app_name.clone(),
                app_pid: snap.app_pid,
                app_exec_path: snap.app_exec_path.clone(),
                workspace: target_ws.clone(),
                placement,
                is_fullscreen: false,
                no_outer_gaps_in_fullscreen: false,
                floating_rect: Some(snap.rect),
                last_applied_physical_rect: None,
                last_applied_virtual_rect: None,
                is_hidden: false,
            },
        );

        self.pending_effects.push(PlatformEffect::EmitEvent(WmEvent {
            event: "window-detected".to_string(),
            window_id: Some(snap.id.0),
            workspace: Some(target_ws),
            prev_workspace: None,
            monitor_id: Some(self.focus.monitor_id),
            app_bundle_id: Some(snap.app_bundle_id),
            app_name: Some(snap.app_name),
            mode: None,
            binding: None,
        }));

        crate::commands::run_on_window_detected(self, snap.id, is_startup);
        self.refresh_model();
        true
    }

    pub fn remove_window(&mut self, window_id: WindowId) -> bool {
        let Some(rec) = self.windows.shift_remove(&window_id) else {
            return false;
        };
        match rec.placement {
            WindowPlacement::Tiled(cid) => {
                if let Some(c) = self.containers.get_mut(&cid) {
                    c.remove_child(TilingChild::Window(window_id));
                }
            }
            WindowPlacement::Floating => {
                if let Some(ws) = self.workspaces.get_mut(&rec.workspace) {
                    ws.floating_windows.retain(|&w| w != window_id);
                }
            }
            WindowPlacement::Minimized(_) => {}
        }
        if let Some(ws) = self.workspaces.get_mut(&rec.workspace) {
            if ws.mru_window == Some(window_id) {
                ws.mru_window = None;
            }
        }
        if self.focus.window_id == Some(window_id) {
            let next_win = self.most_recent_window_in_workspace(&self.focus.workspace);
            self.focus.window_id = next_win;
            if let Some(nw) = next_win {
                self.pending_effects.push(PlatformEffect::FocusWindow { window_id: nw });
            }
        }
        self.refresh_model();
        true
    }

    pub fn update_window_metadata(&mut self, window_id: WindowId, title: Option<String>, rect: Option<Rect>, minimized: Option<bool>) {
        if !self.windows.contains_key(&window_id) {
            return;
        }
        if let Some(t) = title {
            if let Some(w) = self.windows.get_mut(&window_id) {
                w.title = t;
            }
        }
        if let Some(r) = rect {
            let floating_old_ws = self.windows.get_mut(&window_id).and_then(|w| {
                if matches!(w.placement, WindowPlacement::Floating) {
                    w.floating_rect = Some(r);
                    Some(w.workspace.clone())
                } else {
                    None
                }
            });
            if let Some(old_ws) = floating_old_ws {
                let old_mon_id = self.workspaces.get(&old_ws).map(|ws| ws.monitor_id);
                let center = r.center();
                let target = self
                    .monitors
                    .iter()
                    .find(|m| m.info.rect.contains(center))
                    .map(|m| (m.info.id, m.visible_workspace.clone()));
                if let Some((target_mon_id, target_ws)) = target {
                    if Some(target_mon_id) != old_mon_id && target_ws != old_ws {
                        if let Some(ws) = self.workspaces.get_mut(&old_ws) {
                            ws.floating_windows.retain(|&id| id != window_id);
                            if ws.mru_window == Some(window_id) {
                                ws.mru_window = None;
                            }
                        }
                        self.ensure_workspace(&target_ws, Some(target_mon_id));
                        if let Some(ws) = self.workspaces.get_mut(&target_ws) {
                            if !ws.floating_windows.contains(&window_id) {
                                ws.floating_windows.push(window_id);
                            }
                        }
                        if let Some(w) = self.windows.get_mut(&window_id) {
                            w.workspace = target_ws.clone();
                        }
                        if self.focus.window_id == Some(window_id) {
                            self.focus.workspace = target_ws;
                            self.focus.monitor_id = target_mon_id;
                        }
                        self.mark_window_mru(window_id);
                    }
                }
            }
        }
        if let Some(is_min) = minimized {
            let Some(w) = self.windows.get_mut(&window_id) else {
                return;
            };
            let current_placement = w.placement;
            let was_hidden = w.is_hidden;
            let ws_name = w.workspace.clone();
            match (is_min, current_placement) {
                (true, WindowPlacement::Tiled(cid)) => {
                    w.placement = WindowPlacement::Minimized(PrevPlacement::Tiled);
                    if was_hidden {
                        w.is_hidden = false;
                    }
                    if let Some(c) = self.containers.get_mut(&cid) {
                        c.remove_child(TilingChild::Window(window_id));
                    }
                    if was_hidden {
                        self.pending_effects
                            .push(PlatformEffect::ShowWindow { window_id });
                    }
                    self.refresh_model();
                }
                (true, WindowPlacement::Floating) => {
                    w.placement = WindowPlacement::Minimized(PrevPlacement::Floating);
                    if was_hidden {
                        w.is_hidden = false;
                    }
                    if let Some(ws) = self.workspaces.get_mut(&ws_name) {
                        ws.floating_windows.retain(|&id| id != window_id);
                    }
                    if was_hidden {
                        self.pending_effects
                            .push(PlatformEffect::ShowWindow { window_id });
                    }
                    self.refresh_model();
                }
                (false, WindowPlacement::Minimized(prev)) => {
                    match prev {
                        PrevPlacement::Floating => {
                            w.placement = WindowPlacement::Floating;
                            if let Some(ws) = self.workspaces.get_mut(&ws_name) {
                                ws.floating_windows.push(window_id);
                            }
                        }
                        PrevPlacement::Tiled => {
                            let root = self.workspaces[&ws_name].root_container;
                            w.placement = WindowPlacement::Tiled(root);
                            if let Some(c) = self.containers.get_mut(&root) {
                                c.insert_child(TilingChild::Window(window_id), None, None);
                            }
                        }
                    }
                    self.refresh_model();
                }
                _ => {}
            }
        }
    }

    pub fn update_monitors(&mut self, mut new_monitors: Vec<MonitorInfo>) {
        if new_monitors.is_empty() {
            return;
        }
        sort_and_number_monitors(&mut new_monitors);
        let old_slots = std::mem::take(&mut self.monitors);

        // Pair new monitors to old monitors by global closest-distance first (preferring matching
        // `is_main` on ties), so a newly plugged monitor to the left/top never steals an existing
        // monitor's slot before that existing monitor gets a chance to match itself at distance 0.
        let mut pairs: Vec<(f64, bool, usize, usize)> =
            Vec::with_capacity(new_monitors.len() * old_slots.len());
        for (ni, new_m) in new_monitors.iter().enumerate() {
            for (oi, old_m) in old_slots.iter().enumerate() {
                let dist = old_m.info.rect.top_left().distance_to(new_m.rect.top_left());
                let main_mismatch = old_m.info.is_main != new_m.is_main;
                pairs.push((dist, main_mismatch, ni, oi));
            }
        }
        pairs.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });

        let mut new_to_old: Vec<Option<usize>> = vec![None; new_monitors.len()];
        let mut used_old = vec![false; old_slots.len()];
        for (_, _, ni, oi) in pairs {
            if new_to_old[ni].is_none() && !used_old[oi] {
                new_to_old[ni] = Some(oi);
                used_old[oi] = true;
            }
        }

        // Remap workspace monitor_ids atomically in one pass so monitor swaps (1 <-> 2) never
        // collide and collapse onto one monitor.
        let mut id_remap: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        let mut paired: Vec<MonitorSlot> = Vec::with_capacity(new_monitors.len());
        let mut needs_stub: Vec<usize> = Vec::new();
        let mut seen_visible: HashSet<String> = HashSet::new();

        for (ni, new_m) in new_monitors.into_iter().enumerate() {
            let new_id = new_m.id;
            if let Some(oi) = new_to_old[ni] {
                let old_slot = &old_slots[oi];
                id_remap.insert(old_slot.info.id, new_id);
                let vis = old_slot.visible_workspace.clone();
                let prev = old_slot.prev_visible_workspace.clone();
                if !vis.is_empty() && seen_visible.insert(vis.clone()) {
                    paired.push(MonitorSlot {
                        info: new_m,
                        visible_workspace: vis,
                        prev_visible_workspace: prev,
                    });
                } else {
                    paired.push(MonitorSlot {
                        info: new_m,
                        visible_workspace: String::new(),
                        prev_visible_workspace: prev,
                    });
                    needs_stub.push(ni);
                }
            } else {
                paired.push(MonitorSlot {
                    info: new_m,
                    visible_workspace: String::new(),
                    prev_visible_workspace: None,
                });
                needs_stub.push(ni);
            }
        }

        self.monitors = paired;

        let main_id = self.main_monitor_id();
        for ws in self.workspaces.values_mut() {
            if let Some(&mapped) = id_remap.get(&ws.monitor_id) {
                ws.monitor_id = mapped;
            } else {
                ws.monitor_id = main_id;
            }
        }

        // Now that `self.monitors` is populated, pick a distinct stub workspace for every newly
        // added monitor and explicitly bind its `monitor_id` to that monitor.
        for ni in needs_stub {
            let mon_id = self.monitors[ni].info.id;
            let stub = self.pick_stub_workspace(mon_id, "");
            self.ensure_workspace(&stub, Some(mon_id));
            if let Some(ws) = self.workspaces.get_mut(&stub) {
                ws.monitor_id = mon_id;
            }
            self.monitors[ni].visible_workspace = stub;
        }

        // Enforce the invariant that every monitor's visible workspace belongs to that monitor.
        for idx in 0..self.monitors.len() {
            let mon_id = self.monitors[idx].info.id;
            let vis = self.monitors[idx].visible_workspace.clone();
            if !vis.is_empty() {
                self.ensure_workspace(&vis, Some(mon_id));
                if let Some(ws) = self.workspaces.get_mut(&vis) {
                    ws.monitor_id = mon_id;
                }
            }
        }

        let valid_ids: HashSet<usize> = self.monitors.iter().map(|m| m.info.id).collect();
        if !valid_ids.contains(&self.focus.monitor_id) {
            self.focus.monitor_id = main_id;
        }
        self.refresh_model();
    }

    /// Runs workspace GC, force-assignments, and container normalizations (flatten + opposite orientation).
    pub fn refresh_model(&mut self) {
        // 1. Ensure persistent workspaces exist.
        let persistent: Vec<String> = self.config.persistent_workspaces.iter().cloned().collect();
        for name in persistent {
            self.ensure_workspace(&name, None);
        }

        // 2. Enforce workspace-to-monitor-force-assignment.
        let force_keys: Vec<String> = self
            .config
            .workspace_to_monitor_force_assignment
            .keys()
            .cloned()
            .collect();
        for ws_name in force_keys {
            self.ensure_workspace(&ws_name, None);
            if let Some(target_mon) = self.force_assigned_monitor_id(&ws_name) {
                if let Some(ws) = self.workspaces.get_mut(&ws_name) {
                    ws.monitor_id = target_mon;
                }
            }
        }

        // 3. Garbage collect unused non-persistent empty invisible non-focused workspaces.
        let to_remove: Vec<String> = self
            .workspaces
            .keys()
            .filter(|name| {
                !self.config.persistent_workspaces.contains(*name)
                    && !self.is_workspace_visible(name)
                    && self.focus.workspace != **name
                    && self.is_workspace_empty(name)
            })
            .cloned()
            .collect();
        for name in to_remove {
            if let Some(ws) = self.workspaces.shift_remove(&name) {
                self.remove_container_subtree(ws.root_container);
            }
        }

        // 4. Normalize container trees for all workspaces.
        let root_ids: Vec<ContainerId> = self
            .workspaces
            .values()
            .map(|w| w.root_container)
            .collect();
        for root_id in root_ids {
            self.normalize_flatten_and_prune(root_id, true);
            if self.config.enable_normalization_opposite_orientation_for_nested_containers {
                self.normalize_opposite_orientation(root_id, None);
            }
        }

        // 5. Keep focus consistent.
        if !self.workspaces.contains_key(&self.focus.workspace) {
            if let Some(first) = self.monitors.first() {
                self.focus.workspace = first.visible_workspace.clone();
                self.focus.monitor_id = first.info.id;
            }
        } else {
            self.focus.monitor_id = self.workspaces[&self.focus.workspace].monitor_id;
        }
        if let Some(fid) = self.focus.window_id {
            let valid = self
                .windows
                .get(&fid)
                .map(|w| {
                    w.workspace == self.focus.workspace
                        && !matches!(w.placement, WindowPlacement::Minimized(_))
                })
                .unwrap_or(false);
            if !valid {
                self.focus.window_id = self.most_recent_window_in_workspace(&self.focus.workspace);
            }
        }
    }

    fn remove_container_subtree(&mut self, cid: ContainerId) {
        if let Some(c) = self.containers.shift_remove(&cid) {
            for child in c.children {
                if let TilingChild::Container(sub) = child {
                    self.remove_container_subtree(sub);
                }
            }
        }
    }

    fn normalize_flatten_and_prune(&mut self, cid: ContainerId, is_root: bool) {
        let flatten = self.config.enable_normalization_flatten_containers;

        // First recurse into child containers.
        let child_containers: Vec<ContainerId> = self
            .containers
            .get(&cid)
            .map(|c| {
                c.children
                    .iter()
                    .filter_map(|ch| match ch {
                        TilingChild::Container(sub) => Some(*sub),
                        TilingChild::Window(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        for sub in child_containers {
            self.normalize_flatten_and_prune(sub, false);
        }

        // Prune empty non-root child containers.
        let empty_subs: Vec<ContainerId> = self
            .containers
            .get(&cid)
            .map(|c| {
                c.children
                    .iter()
                    .filter_map(|ch| match ch {
                        TilingChild::Container(sub) => {
                            if self.containers.get(sub).map(|sc| sc.children.is_empty()).unwrap_or(true) {
                                Some(*sub)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for sub in empty_subs {
            if let Some(parent) = self.containers.get_mut(&cid) {
                parent.remove_child(TilingChild::Container(sub));
            }
            self.containers.shift_remove(&sub);
        }

        if !flatten {
            return;
        }

        // Root container with single child that is a TilingContainer: adopt its children, layout, orientation.
        // Preserve Layout::Niri roots so consuming all windows into a single vertical column stays in Niri mode.
        if is_root {
            if self
                .containers
                .get(&cid)
                .is_some_and(|c| c.layout == Layout::Niri)
            {
                return;
            }
            loop {
                let sole_sub = self.containers.get(&cid).and_then(|c| {
                    if c.children.len() == 1 {
                        if let TilingChild::Container(sub) = c.children[0] {
                            return Some(sub);
                        }
                    }
                    None
                });
                let Some(sub_id) = sole_sub else {
                    break;
                };
                if let Some(sub) = self.containers.shift_remove(&sub_id) {
                    let adopted_children = sub.children.clone();
                    if let Some(root) = self.containers.get_mut(&cid) {
                        root.layout = sub.layout;
                        root.orientation = sub.orientation;
                        root.children = sub.children;
                        root.weights = sub.weights;
                        root.mru_child = sub.mru_child;
                    }
                    for ch in adopted_children {
                        self.update_child_parent(ch, cid);
                    }
                }
            }
            return;
        }

        // Non-root container with single child: hoist child into parent preserving slot & weight.
        let hoist_info = self.containers.get(&cid).and_then(|c| {
            if c.children.len() == 1 {
                if let ContainerParent::Container(parent_id) = c.parent {
                    return Some((parent_id, c.children[0]));
                }
            }
            None
        });
        if let Some((parent_id, only_child)) = hoist_info {
            let parent_mru = self.containers.get(&parent_id).and_then(|p| p.mru_child);
            if let Some(parent) = self.containers.get_mut(&parent_id) {
                let prev_niri_frac = parent
                    .niri_fractions
                    .get(&TilingChild::Container(cid))
                    .copied();
                if let Some((idx, weight)) = parent.remove_child(TilingChild::Container(cid)) {
                    parent.insert_child(only_child, Some(idx), Some(weight));
                    if let Some(frac) = prev_niri_frac {
                        parent.niri_fractions.insert(only_child, frac);
                    }
                    if parent_mru != Some(TilingChild::Container(cid)) {
                        parent.mru_child = parent_mru;
                    } else {
                        parent.mru_child = Some(only_child);
                    }
                }
            }
            self.update_child_parent(only_child, parent_id);
            self.containers.shift_remove(&cid);
        }
    }

    pub fn update_child_parent(&mut self, child: TilingChild, new_parent: ContainerId) {
        match child {
            TilingChild::Window(wid) => {
                if let Some(w) = self.windows.get_mut(&wid) {
                    w.placement = WindowPlacement::Tiled(new_parent);
                }
            }
            TilingChild::Container(sub_id) => {
                if let Some(sub) = self.containers.get_mut(&sub_id) {
                    sub.parent = ContainerParent::Container(new_parent);
                }
            }
        }
    }

    fn normalize_opposite_orientation(&mut self, cid: ContainerId, parent_orientation: Option<Orientation>) {
        let my_orientation = {
            let Some(c) = self.containers.get_mut(&cid) else {
                return;
            };
            if let Some(po) = parent_orientation {
                c.orientation = po.opposite();
            }
            c.orientation
        };
        let subs: Vec<ContainerId> = self
            .containers
            .get(&cid)
            .map(|c| {
                c.children
                    .iter()
                    .filter_map(|ch| match ch {
                        TilingChild::Container(sub) => Some(*sub),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for sub in subs {
            self.normalize_opposite_orientation(sub, Some(my_orientation));
        }
    }

    fn ancestor_direct_child_of(&self, wid: WindowId, ancestor_cid: ContainerId) -> Option<TilingChild> {
        let Some(WindowPlacement::Tiled(mut cid)) = self.windows.get(&wid).map(|w| w.placement)
        else {
            return None;
        };
        if cid == ancestor_cid {
            return Some(TilingChild::Window(wid));
        }
        while let Some(c) = self.containers.get(&cid) {
            match c.parent {
                ContainerParent::Container(pid) if pid == ancestor_cid => {
                    return Some(TilingChild::Container(cid));
                }
                ContainerParent::Container(pid) => cid = pid,
                ContainerParent::WorkspaceRoot(_) => return None,
            }
        }
        None
    }

    pub fn window_is_in_focus_sensitive_layout(&self, wid: WindowId) -> bool {
        let Some(WindowPlacement::Tiled(mut cid)) = self.windows.get(&wid).map(|w| w.placement)
        else {
            return false;
        };
        while let Some(c) = self.containers.get(&cid) {
            if matches!(c.layout, Layout::Niri | Layout::Accordion) {
                return true;
            }
            match c.parent {
                ContainerParent::Container(pid) => cid = pid,
                ContainerParent::WorkspaceRoot(_) => break,
            }
        }
        false
    }

    pub fn drain_effects(&mut self) -> Vec<PlatformEffect> {
        std::mem::take(&mut self.pending_effects)
    }
}

pub fn sort_and_number_monitors(monitors: &mut [MonitorInfo]) {
    monitors.sort_by(|a, b| {
        a.rect
            .min_x()
            .partial_cmp(&b.rect.min_x())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.rect
                    .min_y()
                    .partial_cmp(&b.rect.min_y())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    for (i, m) in monitors.iter_mut().enumerate() {
        m.id = i + 1;
    }
}
