use crate::tree::{ContainerId, TilingChild, WmState};
use aerospace_core::model::{Layout, Orientation, Rect};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
