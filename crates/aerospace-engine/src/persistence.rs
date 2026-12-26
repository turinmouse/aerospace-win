use crate::tree::{ContainerId, ContainerParent, TilingChild, WindowPlacement, WmState};
use aerospace_core::model::{Layout, Orientation, Rect, WindowId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SAVED_LAYOUT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub version: u32,
    pub monitors: Vec<SavedMonitor>,
    pub workspaces: Vec<SavedWorkspace>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedMonitor {
    pub id: usize,
    pub name: String,
    pub visible_workspace: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub name: String,
    pub monitor_id: usize,
    pub root: SavedContainer,
    pub floating: Vec<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedContainer {
    pub layout: Layout,
    pub orientation: Orientation,
    pub children: Vec<SavedNode>,
    pub weights: Vec<f64>,
    pub niri_fractions: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedNode {
    Window(SavedWindow),
    Container(SavedContainer),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub window_id: u64,
    pub app_bundle_id: String,
    pub app_name: String,
    pub title: String,
    pub is_fullscreen: bool,
    pub floating_rect: Option<SavedRect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl SavedRect {
    pub fn from_rect(rect: Rect) -> Self {
        Self {
            x: rect.x.round() as i32,
            y: rect.y.round() as i32,
            width: rect.width.round() as i32,
            height: rect.height.round() as i32,
        }
    }

    pub fn to_rect(self) -> Rect {
        Rect::new(
            self.x as f64,
            self.y as f64,
            self.width as f64,
            self.height as f64,
        )
    }
}

fn round_decimals(value: f64, factor: f64) -> f64 {
    let rounded = (value * factor).round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn saved_window(state: &WmState, wid: aerospace_core::model::WindowId) -> Option<SavedWindow> {
    let rec = state.windows.get(&wid)?;
    Some(SavedWindow {
        window_id: rec.id.0,
        app_bundle_id: rec.app_bundle_id.clone(),
        app_name: rec.app_name.clone(),
        title: rec.title.clone(),
        is_fullscreen: rec.is_fullscreen,
        floating_rect: rec.floating_rect.map(SavedRect::from_rect),
    })
}

fn saved_container(state: &WmState, cid: ContainerId) -> SavedContainer {
    let Some(container) = state.containers.get(&cid) else {
        return SavedContainer {
            layout: Layout::Tiles,
            orientation: Orientation::Horizontal,
            children: Vec::new(),
            weights: Vec::new(),
            niri_fractions: Vec::new(),
        };
    };

    let mut children = Vec::with_capacity(container.children.len());
    let mut weights = Vec::with_capacity(container.children.len());
    let mut niri_fractions = Vec::with_capacity(container.children.len());

    for &child in &container.children {
        let node = match child {
            TilingChild::Window(wid) => match saved_window(state, wid) {
                Some(w) => SavedNode::Window(w),
                None => continue,
            },
            TilingChild::Container(sub_id) => {
                if !state.containers.contains_key(&sub_id) {
                    continue;
                }
                SavedNode::Container(saved_container(state, sub_id))
            }
        };
        let weight = container.weights.get(&child).copied().unwrap_or(1.0);
        let niri_frac = container
            .niri_fractions
            .get(&child)
            .copied()
            .map(|f| round_decimals(f, 10_000.0));

        children.push(node);
        weights.push(round_decimals(weight, 100.0));
        niri_fractions.push(niri_frac);
    }

    SavedContainer {
        layout: container.layout,
        orientation: container.orientation,
        children,
        weights,
        niri_fractions,
    }
}

fn container_has_windows(container: &SavedContainer) -> bool {
    container.children.iter().any(|child| match child {
        SavedNode::Window(_) => true,
        SavedNode::Container(sub) => container_has_windows(sub),
    })
}

impl SavedLayout {
    pub fn from_state(state: &WmState) -> Self {
        let monitors: Vec<SavedMonitor> = state
            .monitors
            .iter()
            .map(|m| SavedMonitor {
                id: m.info.id,
                name: m.info.name.clone(),
                visible_workspace: m.visible_workspace.clone(),
            })
            .collect();

        let visible_workspaces: HashSet<&str> = state
            .monitors
            .iter()
            .map(|m| m.visible_workspace.as_str())
            .collect();

        let mut workspaces: Vec<SavedWorkspace> = state
            .workspaces
            .values()
            .filter_map(|ws| {
                let root = saved_container(state, ws.root_container);
                let floating: Vec<SavedWindow> = ws
                    .floating_windows
                    .iter()
                    .filter_map(|&wid| saved_window(state, wid))
                    .collect();

                let is_visible = visible_workspaces.contains(ws.name.as_str());
                if !is_visible && floating.is_empty() && !container_has_windows(&root) {
                    return None;
                }

                Some(SavedWorkspace {
                    name: ws.name.clone(),
                    monitor_id: ws.monitor_id,
                    root,
                    floating,
                })
            })
            .collect();

        workspaces.sort_by(|a, b| a.name.cmp(&b.name));

        Self {
            version: SAVED_LAYOUT_VERSION,
            monitors,
            workspaces,
        }
    }
}

pub fn serialize_layout(state: &WmState) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&SavedLayout::from_state(state))
}

pub fn deserialize_layout(json: &str) -> Result<SavedLayout, serde_json::Error> {
    serde_json::from_str(json)
}

fn collect_saved_windows_in_container<'a>(
    container: &'a SavedContainer,
    out: &mut Vec<&'a SavedWindow>,
) {
    for child in &container.children {
        match child {
            SavedNode::Window(w) => out.push(w),
            SavedNode::Container(sub) => collect_saved_windows_in_container(sub, out),
        }
    }
}

fn match_saved_windows(state: &WmState, saved: &SavedLayout) -> HashMap<usize, WindowId> {
    let mut slots: Vec<&SavedWindow> = Vec::new();
    for ws in &saved.workspaces {
        collect_saved_windows_in_container(&ws.root, &mut slots);
        for fw in &ws.floating {
            slots.push(fw);
        }
    }

    let mut live_ids: Vec<WindowId> = state.windows.keys().copied().collect();
    live_ids.sort_by_key(|w| w.0);

    let mut matched: HashMap<usize, WindowId> = HashMap::new();
    let mut claimed: HashSet<WindowId> = HashSet::new();

    // Pass 1: exact HWND / WindowId match (handles daemon restarts without app restarts).
    for (idx, sw) in slots.iter().enumerate() {
        let wid = WindowId(sw.window_id);
        if state.windows.contains_key(&wid) && claimed.insert(wid) {
            matched.insert(idx, wid);
        }
    }

    // Pass 2: exact app_bundle_id + title match (handles app restarts / reboots).
    for (idx, sw) in slots.iter().enumerate() {
        if matched.contains_key(&idx) || sw.app_bundle_id.is_empty() {
            continue;
        }
        if let Some(&wid) = live_ids.iter().find(|&&wid| {
            !claimed.contains(&wid)
                && state.windows.get(&wid).is_some_and(|w| {
                    w.app_bundle_id == sw.app_bundle_id && w.title == sw.title
                })
        }) {
            claimed.insert(wid);
            matched.insert(idx, wid);
        }
    }

    // Pass 3: fallback by app_bundle_id (or app_name if bundle_id is empty).
    for (idx, sw) in slots.iter().enumerate() {
        if matched.contains_key(&idx) {
            continue;
        }
        if let Some(&wid) = live_ids.iter().find(|&&wid| {
            !claimed.contains(&wid)
                && state.windows.get(&wid).is_some_and(|w| {
                    if !sw.app_bundle_id.is_empty() {
                        w.app_bundle_id == sw.app_bundle_id
                    } else {
                        !sw.app_name.is_empty() && w.app_name == sw.app_name
                    }
                })
        }) {
            claimed.insert(wid);
            matched.insert(idx, wid);
        }
    }

    matched
}

fn detach_window_from_current_workspace(state: &mut WmState, wid: WindowId) {
    let Some(w) = state.windows.get(&wid) else {
        return;
    };
    let ws_name = w.workspace.clone();
    match w.placement {
        WindowPlacement::Tiled(cid) => {
            if let Some(c) = state.containers.get_mut(&cid) {
                c.remove_child(TilingChild::Window(wid));
            }
        }
        WindowPlacement::Floating => {
            if let Some(ws) = state.workspaces.get_mut(&ws_name) {
                ws.floating_windows.retain(|&id| id != wid);
            }
        }
        WindowPlacement::Minimized(_) => {}
    }
    if let Some(ws) = state.workspaces.get_mut(&ws_name) {
        if ws.mru_window == Some(wid) {
            ws.mru_window = None;
        }
    }
}

fn populate_container_from_saved(
    state: &mut WmState,
    cid: ContainerId,
    ws_name: &str,
    saved: &SavedContainer,
    matched: &HashMap<usize, WindowId>,
    slot_cursor: &mut usize,
) -> usize {
    if let Some(c) = state.containers.get_mut(&cid) {
        c.layout = saved.layout;
        c.orientation = saved.orientation;
    }

    let mut placed_tiled = 0usize;
    for (i, node) in saved.children.iter().enumerate() {
        let weight = saved
            .weights
            .get(i)
            .copied()
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0);
        let niri_frac = saved
            .niri_fractions
            .get(i)
            .copied()
            .flatten()
            .filter(|f| f.is_finite() && (0.15..=1.0).contains(f));

        match node {
            SavedNode::Window(sw) => {
                let slot = *slot_cursor;
                *slot_cursor += 1;
                let Some(&wid) = matched.get(&slot) else {
                    continue;
                };
                let is_minimized = state
                    .windows
                    .get(&wid)
                    .is_some_and(|w| matches!(w.placement, WindowPlacement::Minimized(_)));
                if let Some(w) = state.windows.get_mut(&wid) {
                    w.workspace = ws_name.to_string();
                    w.is_fullscreen = sw.is_fullscreen;
                    if let Some(fr) = sw.floating_rect {
                        w.floating_rect = Some(fr.to_rect());
                    }
                    if !is_minimized {
                        w.placement = WindowPlacement::Tiled(cid);
                    }
                }
                if !is_minimized {
                    if let Some(c) = state.containers.get_mut(&cid) {
                        let child = TilingChild::Window(wid);
                        c.insert_child(child, None, Some(weight));
                        if let Some(f) = niri_frac {
                            c.niri_fractions.insert(child, f);
                        }
                    }
                    placed_tiled += 1;
                }
            }
            SavedNode::Container(sub) => {
                let sub_id = state.alloc_container(
                    ContainerParent::Container(cid),
                    sub.layout,
                    sub.orientation,
                );
                let sub_count = populate_container_from_saved(
                    state,
                    sub_id,
                    ws_name,
                    sub,
                    matched,
                    slot_cursor,
                );
                if sub_count > 0 {
                    if let Some(c) = state.containers.get_mut(&cid) {
                        let child = TilingChild::Container(sub_id);
                        c.insert_child(child, None, Some(weight));
                        if let Some(f) = niri_frac {
                            c.niri_fractions.insert(child, f);
                        }
                    }
                    placed_tiled += sub_count;
                } else {
                    state.containers.shift_remove(&sub_id);
                }
            }
        }
    }

    placed_tiled
}

/// Restores saved workspaces, container trees, weights, floating rects, and visible workspaces
/// onto `state` for any currently live windows that match `saved`.
/// Returns the number of live windows restored from `saved`.
pub fn restore_layout(state: &mut WmState, saved: &SavedLayout) -> usize {
    if saved.version != SAVED_LAYOUT_VERSION {
        return 0;
    }

    let matched = match_saved_windows(state, saved);
    let restored_count = matched.len();

    for &wid in matched.values() {
        detach_window_from_current_workspace(state, wid);
    }

    let mut slot_cursor = 0usize;
    for sws in &saved.workspaces {
        let preferred_mon = state
            .monitor_slot(sws.monitor_id)
            .map(|m| m.info.id)
            .unwrap_or_else(|| state.main_monitor_id());
        state.ensure_workspace(&sws.name, Some(preferred_mon));

        let target_mon = state
            .force_assigned_monitor_id(&sws.name)
            .unwrap_or(preferred_mon);
        if let Some(ws) = state.workspaces.get_mut(&sws.name) {
            ws.monitor_id = target_mon;
        }

        let root_id = state.workspaces[&sws.name].root_container;
        populate_container_from_saved(
            state,
            root_id,
            &sws.name,
            &sws.root,
            &matched,
            &mut slot_cursor,
        );

        for fw in &sws.floating {
            let slot = slot_cursor;
            slot_cursor += 1;
            let Some(&wid) = matched.get(&slot) else {
                continue;
            };
            let is_minimized = state
                .windows
                .get(&wid)
                .is_some_and(|w| matches!(w.placement, WindowPlacement::Minimized(_)));
            if let Some(w) = state.windows.get_mut(&wid) {
                w.workspace = sws.name.clone();
                w.is_fullscreen = fw.is_fullscreen;
                if let Some(fr) = fw.floating_rect {
                    w.floating_rect = Some(fr.to_rect());
                }
                if !is_minimized {
                    w.placement = WindowPlacement::Floating;
                }
            }
            if !is_minimized {
                if let Some(ws) = state.workspaces.get_mut(&sws.name) {
                    if !ws.floating_windows.contains(&wid) {
                        ws.floating_windows.push(wid);
                    }
                }
            }
        }
    }

    for sm in &saved.monitors {
        let target_mon_id = state
            .monitor_slot(sm.id)
            .map(|m| m.info.id)
            .or_else(|| {
                state
                    .monitors
                    .iter()
                    .find(|m| m.info.name == sm.name)
                    .map(|m| m.info.id)
            });
        if let Some(mon_id) = target_mon_id {
            let _ = state.set_visible_workspace(mon_id, &sm.visible_workspace);
        }
    }

    state.refresh_model();
    restored_count
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AutoSavePhase {
    Clean,
    Dirty { pending: String, since: Instant },
}

#[derive(Debug, Clone)]
pub struct LayoutAutoSaver {
    idle_duration: Duration,
    last_saved: Option<String>,
    phase: AutoSavePhase,
}

impl LayoutAutoSaver {
    pub fn new(idle_duration: Duration, initial_saved: Option<String>) -> Self {
        Self {
            idle_duration,
            last_saved: initial_saved,
            phase: AutoSavePhase::Clean,
        }
    }

    pub fn observe(&mut self, state: &WmState, now: Instant) {
        let json = match serialize_layout(state) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("failed to serialize layout state: {e}");
                return;
            }
        };

        if self.last_saved.as_deref() == Some(json.as_str()) {
            self.phase = AutoSavePhase::Clean;
            return;
        }

        if let AutoSavePhase::Dirty { ref pending, .. } = self.phase {
            if *pending == json {
                return;
            }
        }

        self.phase = AutoSavePhase::Dirty {
            pending: json,
            since: now,
        };
    }

    pub fn time_until_flush(&self, now: Instant) -> Option<Duration> {
        match &self.phase {
            AutoSavePhase::Clean => None,
            AutoSavePhase::Dirty { since, .. } => {
                Some(self.idle_duration.saturating_sub(now.saturating_duration_since(*since)))
            }
        }
    }

    pub fn flush_if_ready(&mut self, now: Instant, path: &Path) -> std::io::Result<bool> {
        let (pending_matches_saved, ready) = match &self.phase {
            AutoSavePhase::Clean => return Ok(false),
            AutoSavePhase::Dirty { pending, since } => {
                let matches = self.last_saved.as_deref() == Some(pending.as_str());
                let is_ready = now.saturating_duration_since(*since) >= self.idle_duration;
                (matches, is_ready)
            }
        };

        if pending_matches_saved {
            self.phase = AutoSavePhase::Clean;
            return Ok(false);
        }
        if !ready {
            return Ok(false);
        }

        let write_result = if let AutoSavePhase::Dirty { ref pending, .. } = self.phase {
            write_atomic(path, pending)
        } else {
            return Ok(false);
        };

        if let Err(err) = write_result {
            if let AutoSavePhase::Dirty { ref mut since, .. } = self.phase {
                *since = now;
            }
            return Err(err);
        }

        if let AutoSavePhase::Dirty { pending, .. } =
            std::mem::replace(&mut self.phase, AutoSavePhase::Clean)
        {
            self.last_saved = Some(pending);
        }
        Ok(true)
    }
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(".tmp");
    PathBuf::from(os)
}

fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp_path = temp_path_for(path);
    std::fs::write(&tmp_path, content.as_bytes())?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}
