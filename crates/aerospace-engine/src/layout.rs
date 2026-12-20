use crate::tree::{ContainerId, PlatformEffect, TilingChild, WindowPlacement, WmState};
use aerospace_core::config::ResolvedGaps;
use aerospace_core::model::{Layout, MonitorInfo, Orientation, Point, Rect, WindowId};

pub fn padded_monitor_rect(monitor: &MonitorInfo, gaps: ResolvedGaps) -> Rect {
    Rect::new(
        monitor.visible_rect.x + gaps.outer_left as f64,
        monitor.visible_rect.y + gaps.outer_top as f64,
        monitor.visible_rect.width - (gaps.outer_left + gaps.outer_right) as f64,
        monitor.visible_rect.height - (gaps.outer_top + gaps.outer_bottom) as f64,
    )
}

/// Computes layout for all visible workspaces (unhiding & positioning them first),
/// then hides windows of invisible workspaces (unless WM is disabled, in which case all are unhidden).
pub fn apply_layout(state: &mut WmState) {
    if !state.enabled {
        let hidden_ids: Vec<WindowId> = state
            .windows
            .values()
            .filter(|w| w.is_hidden)
            .map(|w| w.id)
            .collect();
        for wid in hidden_ids {
            if let Some(w) = state.windows.get_mut(&wid) {
                w.is_hidden = false;
            }
            state.pending_effects.push(PlatformEffect::ShowWindow { window_id: wid });
        }
        return;
    }

    let sorted_monitors = state.monitor_infos();
    let visible_ws: Vec<(String, MonitorInfo)> = state
        .monitors
        .iter()
        .map(|m| (m.visible_workspace.clone(), m.info.clone()))
        .collect();

    // 1. Lay out & unhide visible workspaces first to minimize flicker.
    for (ws_name, mon_info) in &visible_ws {
        let gaps = state.config.gaps.resolve_for(mon_info, &sorted_monitors);
        let padded = padded_monitor_rect(mon_info, gaps);
        let Some(ws) = state.workspaces.get(ws_name).cloned() else {
            continue;
        };

        layout_container(
            state,
            ws.root_container,
            padded.top_left(),
            padded.width,
            padded.height,
            padded,
            mon_info,
            gaps,
        );

        for wid in ws.floating_windows {
            layout_floating_window(state, wid, mon_info, padded);
        }
    }

    // 2. Hide windows belonging to non-visible workspaces.
    let visible_names: std::collections::HashSet<&str> =
        visible_ws.iter().map(|(n, _)| n.as_str()).collect();
    let to_hide: Vec<WindowId> = state
        .windows
        .values()
        .filter(|w| {
            !visible_names.contains(w.workspace.as_str())
                && !matches!(w.placement, WindowPlacement::Minimized(_))
                && !w.is_hidden
        })
        .map(|w| w.id)
        .collect();

    for wid in to_hide {
        if let Some(w) = state.windows.get_mut(&wid) {
            w.is_hidden = true;
        }
        state.pending_effects.push(PlatformEffect::HideWindow { window_id: wid });
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_container(
    state: &mut WmState,
    cid: ContainerId,
    origin: Point,
    width: f64,
    height: f64,
    virtual_rect: Rect,
    monitor: &MonitorInfo,
    gaps: ResolvedGaps,
) {
    let Some(container) = state.containers.get(&cid).cloned() else {
        return;
    };
    let n = container.children.len();
    if n == 0 {
        return;
    }

    match container.layout {
        Layout::Tiles => {
            let orientation = container.orientation;
            let target_dim = match orientation {
                Orientation::Horizontal => width,
                Orientation::Vertical => height,
            };
            let raw_gap = match orientation {
                Orientation::Horizontal => gaps.inner_horizontal as f64,
                Orientation::Vertical => gaps.inner_vertical as f64,
            };

            let sum_weights: f64 = container
                .children
                .iter()
                .map(|ch| container.weights.get(ch).copied().unwrap_or(1.0))
                .sum();
            let delta = (target_dim - sum_weights) / n as f64;

            let mut point = origin;
            let mut virtual_point = virtual_rect.top_left();
            let last_idx = n - 1;

            for (i, &child) in container.children.iter().enumerate() {
                let prev_w = container.weights.get(&child).copied().unwrap_or(1.0);
                let w_i = (prev_w + delta).max(1.0);
                if let Some(c_mut) = state.containers.get_mut(&cid) {
                    c_mut.weights.insert(child, w_i);
                }

                let leading_shave = if i == 0 { 0.0 } else { raw_gap / 2.0 };
                let trailing_shave = if i == last_idx { 0.0 } else { raw_gap / 2.0 };
                let gap = leading_shave + trailing_shave;

                let child_point = if i == 0 {
                    point
                } else {
                    point.adding_offset(orientation, raw_gap / 2.0)
                };
                let (child_w, child_h, child_virtual) = match orientation {
                    Orientation::Horizontal => (
                        (w_i - gap).max(1.0),
                        height.max(1.0),
                        Rect::new(virtual_point.x, virtual_point.y, w_i, height),
                    ),
                    Orientation::Vertical => (
                        width.max(1.0),
                        (w_i - gap).max(1.0),
                        Rect::new(virtual_point.x, virtual_point.y, width, w_i),
                    ),
                };

                layout_child(
                    state,
                    child,
                    child_point,
                    child_w,
                    child_h,
                    child_virtual,
                    monitor,
                    gaps,
                );

                point = point.adding_offset(orientation, w_i);
                virtual_point = virtual_point.adding_offset(orientation, w_i);
            }
        }
        Layout::Accordion => {
            let orientation = container.orientation;
            let p = state.config.accordion_padding as f64;
            let mru_idx = container
                .effective_mru_child()
                .and_then(|m| container.child_index(m))
                .unwrap_or(0);

            for (idx, &child) in container.children.iter().enumerate() {
                // Exact upstream switch priority!
                let (l_pad, r_pad) = if idx == 0 && n == 1 {
                    (0.0, 0.0)
                } else if idx == 0 {
                    (0.0, p)
                } else if idx == n - 1 {
                    (p, 0.0)
                } else if idx + 1 == mru_idx {
                    (0.0, 2.0 * p)
                } else if idx == mru_idx + 1 {
                    (2.0 * p, 0.0)
                } else {
                    (p, p)
                };

                let (child_point, child_w, child_h) = match orientation {
                    Orientation::Horizontal => (
                        Point::new(origin.x + l_pad, origin.y),
                        (width - l_pad - r_pad).max(1.0),
                        height.max(1.0),
                    ),
                    Orientation::Vertical => (
                        Point::new(origin.x, origin.y + l_pad),
                        width.max(1.0),
                        (height - l_pad - r_pad).max(1.0),
                    ),
                };

                layout_child(
                    state,
                    child,
                    child_point,
                    child_w,
                    child_h,
                    virtual_rect,
                    monitor,
                    gaps,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_child(
    state: &mut WmState,
    child: TilingChild,
    point: Point,
    width: f64,
    height: f64,
    virtual_rect: Rect,
    monitor: &MonitorInfo,
    gaps: ResolvedGaps,
) {
    match child {
        TilingChild::Container(sub_id) => {
            layout_container(state, sub_id, point, width, height, virtual_rect, monitor, gaps);
        }
        TilingChild::Window(wid) => {
            let Some(w) = state.windows.get(&wid) else {
                return;
            };
            let ws_name = w.workspace.clone();
            let is_mru = state.most_recent_window_in_workspace(&ws_name) == Some(wid);
            let is_fs = w.is_fullscreen && is_mru;
            let no_outer_gaps = w.no_outer_gaps_in_fullscreen;
            let was_hidden = w.is_hidden;

            let physical = if is_fs {
                if no_outer_gaps {
                    monitor.visible_rect
                } else {
                    padded_monitor_rect(monitor, gaps)
                }
            } else {
                Rect::new(point.x, point.y, width, height)
            };

            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.last_applied_virtual_rect = Some(virtual_rect);
                w_mut.last_applied_physical_rect = if is_fs { None } else { Some(physical) };
                if !is_fs {
                    w_mut.is_fullscreen = false;
                }
                w_mut.is_hidden = false;
            }

            if was_hidden {
                state.pending_effects.push(PlatformEffect::ShowWindow { window_id: wid });
            }
            state.pending_effects.push(PlatformEffect::SetWindowRect {
                window_id: wid,
                rect: physical,
            });
        }
    }
}

fn layout_floating_window(
    state: &mut WmState,
    wid: WindowId,
    target_monitor: &MonitorInfo,
    padded: Rect,
) {
    let Some(w) = state.windows.get(&wid).cloned() else {
        return;
    };
    if let Some(w_mut) = state.windows.get_mut(&wid) {
        w_mut.last_applied_physical_rect = None;
        w_mut.last_applied_virtual_rect = None;
        w_mut.is_hidden = false;
    }
    if w.is_hidden {
        state.pending_effects.push(PlatformEffect::ShowWindow { window_id: wid });
    }
    if w.is_fullscreen {
        let fs_rect = if w.no_outer_gaps_in_fullscreen {
            target_monitor.visible_rect
        } else {
            padded
        };
        state.pending_effects.push(PlatformEffect::SetWindowRect {
            window_id: wid,
            rect: fs_rect,
        });
        return;
    }

    if let Some(cur_rect) = w.floating_rect {
        // If floating window's center is outside target monitor, project proportionally.
        if !target_monitor.rect.contains(cur_rect.center()) {
            let src_mon = state
                .monitors
                .iter()
                .map(|m| &m.info)
                .min_by(|a, b| {
                    a.rect
                        .center()
                        .distance_to(cur_rect.center())
                        .partial_cmp(&b.rect.center().distance_to(cur_rect.center()))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .cloned();
            let projected = if let Some(src) = src_mon {
                let rel_x = if src.visible_rect.width > 0.0 {
                    (cur_rect.x - src.visible_rect.x) / src.visible_rect.width
                } else {
                    0.1
                };
                let rel_y = if src.visible_rect.height > 0.0 {
                    (cur_rect.y - src.visible_rect.y) / src.visible_rect.height
                } else {
                    0.1
                };
                let raw_x = target_monitor.visible_rect.x + rel_x * target_monitor.visible_rect.width;
                let raw_y = target_monitor.visible_rect.y + rel_y * target_monitor.visible_rect.height;
                let clamped_x = raw_x.clamp(
                    target_monitor.visible_rect.min_x(),
                    (target_monitor.visible_rect.max_x() - cur_rect.width)
                        .max(target_monitor.visible_rect.min_x()),
                );
                let clamped_y = raw_y.clamp(
                    target_monitor.visible_rect.min_y(),
                    (target_monitor.visible_rect.max_y() - cur_rect.height)
                        .max(target_monitor.visible_rect.min_y()),
                );
                Rect::new(clamped_x, clamped_y, cur_rect.width, cur_rect.height)
            } else {
                cur_rect
            };
            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.floating_rect = Some(projected);
            }
            state.pending_effects.push(PlatformEffect::SetWindowRect {
                window_id: wid,
                rect: projected,
            });
        }
    }
}
