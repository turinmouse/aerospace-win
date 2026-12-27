use crate::tree::{
    ContainerId, PendingFocusCallback, PlatformEffect, ScrollMove, TilingChild, WindowPlacement,
    WmState,
};
use aerospace_core::config::{NiriCenterFocused, ResolvedGaps};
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
            &sorted_monitors,
            gaps,
            None,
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
            w.last_applied_physical_rect = None;
        }
        state.pending_effects.push(PlatformEffect::HideWindow { window_id: wid });
    }

    // 3. Fire deferred focus callbacks AFTER layout has updated all physical rects, so callbacks
    //    like `move-mouse window-force-center` see fresh geometry without re-running layout.
    if !state.in_callback && !state.pending_focus_callbacks.is_empty() {
        let callbacks = std::mem::take(&mut state.pending_focus_callbacks);
        state.in_callback = true;
        for cb in callbacks {
            let expr = match cb {
                PendingFocusCallback::OnFocusChanged => state.config.on_focus_changed.clone(),
                PendingFocusCallback::OnFocusedMonitorChanged => {
                    state.config.on_focused_monitor_changed.clone()
                }
            };
            if !expr.is_empty() {
                let _ = crate::commands::execute_shell(
                    state,
                    &expr,
                    &crate::commands::ExecContext::default(),
                );
            }
        }
        state.in_callback = false;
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
    all_monitors: &[MonitorInfo],
    gaps: ResolvedGaps,
    mut scroll_collect: Option<&mut Vec<(WindowId, Rect, Rect)>>,
) {
    let Some(container) = state.containers.get(&cid).cloned() else {
        return;
    };
    let n = container.children.len();
    if n == 0 {
        if container.layout == Layout::Niri {
            if let Some(c_mut) = state.containers.get_mut(&cid) {
                c_mut.scroll_offset = 0.0;
                c_mut.niri_scroll_initialized = false;
            }
        }
        return;
    }

    match container.layout {
        Layout::Tiles => {
            let orientation = container.orientation;
            let target_dim = match orientation {
                Orientation::Horizontal => width,
                Orientation::Vertical => height,
            }
            .max(1.0);
            let raw_gap = match orientation {
                Orientation::Horizontal => gaps.inner_horizontal as f64,
                Orientation::Vertical => gaps.inner_vertical as f64,
            };

            let raw_weights: Vec<f64> = container
                .children
                .iter()
                .map(|ch| container.weights.get(ch).copied().unwrap_or(1.0).max(0.0))
                .collect();
            let sum_weights: f64 = raw_weights.iter().sum();

            let mut child_dims: Vec<f64> = if sum_weights > 0.0 {
                let scale = target_dim / sum_weights;
                raw_weights.iter().map(|&w| (w * scale).max(1.0)).collect()
            } else {
                vec![(target_dim / n as f64).max(1.0); n]
            };

            let total_dim: f64 = child_dims.iter().sum();
            if total_dim > target_dim {
                let excess = total_dim - target_dim;
                let reducible: f64 = child_dims.iter().map(|&w| (w - 1.0).max(0.0)).sum();
                if reducible > 0.0 {
                    let factor = (excess / reducible).min(1.0);
                    for w in &mut child_dims {
                        let slack = (*w - 1.0).max(0.0);
                        *w -= slack * factor;
                    }
                }
                let new_total: f64 = child_dims.iter().sum();
                if new_total > target_dim && new_total > 0.0 {
                    let s = target_dim / new_total;
                    for w in &mut child_dims {
                        *w *= s;
                    }
                }
            }

            let mut point = origin;
            let mut virtual_point = virtual_rect.top_left();
            let last_idx = n - 1;

            for (i, &child) in container.children.iter().enumerate() {
                let w_i = child_dims[i];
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
                    all_monitors,
                    gaps,
                    scroll_collect.as_deref_mut(),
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
                    all_monitors,
                    gaps,
                    scroll_collect.as_deref_mut(),
                );
            }
        }
        Layout::Niri => {
            layout_niri_container(
                state,
                cid,
                &container,
                origin,
                width,
                height,
                monitor,
                all_monitors,
                gaps,
            );
        }
    }
}

const MIN_SEAM_PEEK_PX: f64 = 120.0;

fn clip_niri_column_for_seam(
    s0: f64,
    s1: f64,
    viewport: f64,
    is_focused: bool,
    has_neighbor_neg: bool,
    has_neighbor_pos: bool,
) -> Option<(f64, f64)> {
    if !(s1 > 1.0 && s0 < viewport - 1.0) {
        return None;
    }
    let mut phys_s0 = s0;
    let mut phys_s1 = s1;
    let mut clipped = false;
    if !is_focused {
        if phys_s0 < -1.0 && has_neighbor_neg {
            phys_s0 = 0.0;
            clipped = true;
        }
        if phys_s1 > viewport + 1.0 && has_neighbor_pos {
            phys_s1 = viewport;
            clipped = true;
        }
    }
    let phys_w = phys_s1 - phys_s0;
    if (clipped && phys_w < MIN_SEAM_PEEK_PX) || phys_w < 1.0 {
        return None;
    }
    Some((phys_s0, phys_w))
}

fn has_adjacent_monitor(
    monitor: &MonitorInfo,
    all_monitors: &[MonitorInfo],
    orientation: Orientation,
    positive: bool,
) -> bool {
    for other in all_monitors {
        if other.id == monitor.id {
            continue;
        }
        match orientation {
            Orientation::Horizontal => {
                let y_overlap = other.rect.min_y() < monitor.rect.max_y()
                    && other.rect.max_y() > monitor.rect.min_y();
                if !y_overlap {
                    continue;
                }
                let touching = if positive {
                    (other.rect.min_x() - monitor.rect.max_x()).abs() <= 4.0
                } else {
                    (monitor.rect.min_x() - other.rect.max_x()).abs() <= 4.0
                };
                if touching {
                    return true;
                }
            }
            Orientation::Vertical => {
                let x_overlap = other.rect.min_x() < monitor.rect.max_x()
                    && other.rect.max_x() > monitor.rect.min_x();
                if !x_overlap {
                    continue;
                }
                let touching = if positive {
                    (other.rect.min_y() - monitor.rect.max_y()).abs() <= 4.0
                } else {
                    (monitor.rect.min_y() - other.rect.max_y()).abs() <= 4.0
                };
                if touching {
                    return true;
                }
            }
        }
    }
    false
}

fn shift_rect(r: Rect, orientation: Orientation, delta: f64) -> Rect {
    match orientation {
        Orientation::Horizontal => Rect::new(r.x + delta, r.y, r.width, r.height),
        Orientation::Vertical => Rect::new(r.x, r.y + delta, r.width, r.height),
    }
}

fn child_contains_window(state: &WmState, child: TilingChild, target: WindowId) -> bool {
    match child {
        TilingChild::Window(wid) => wid == target,
        TilingChild::Container(sub) => state.containers.get(&sub).is_some_and(|c| {
            c.children
                .iter()
                .any(|&ch| child_contains_window(state, ch, target))
        }),
    }
}

fn collect_leaf_windows(state: &WmState, child: TilingChild, out: &mut Vec<WindowId>) {
    match child {
        TilingChild::Window(wid) => out.push(wid),
        TilingChild::Container(sub) => {
            if let Some(c) = state.containers.get(&sub) {
                for &ch in &c.children {
                    collect_leaf_windows(state, ch, out);
                }
            }
        }
    }
}

fn is_window_in_pending_scroll(state: &WmState, wid: WindowId) -> bool {
    state.pending_effects.iter().any(|eff| match eff {
        PlatformEffect::AnimateScroll {
            moves, hide_after, ..
        } => moves.iter().any(|m| m.window_id == wid) || hide_after.contains(&wid),
        _ => false,
    })
}

#[allow(clippy::too_many_arguments)]
fn layout_niri_container(
    state: &mut WmState,
    cid: ContainerId,
    container: &crate::tree::TilingContainer,
    origin: Point,
    width: f64,
    height: f64,
    monitor: &MonitorInfo,
    all_monitors: &[MonitorInfo],
    gaps: ResolvedGaps,
) {
    let n = container.children.len();
    if n == 0 {
        return;
    }

    let orientation = container.orientation;
    let viewport = match orientation {
        Orientation::Horizontal => width.max(1.0),
        Orientation::Vertical => height.max(1.0),
    };
    let gap = match orientation {
        Orientation::Horizontal => gaps.inner_horizontal as f64,
        Orientation::Vertical => gaps.inner_vertical as f64,
    };
    let default_frac = state.config.niri.default_column_fraction();

    let mut col_w = Vec::with_capacity(n);
    let mut col_start = Vec::with_capacity(n);
    let mut col_end = Vec::with_capacity(n);
    let mut cursor = 0.0f64;

    for (i, &child) in container.children.iter().enumerate() {
        let frac = container
            .niri_fractions
            .get(&child)
            .copied()
            .unwrap_or(default_frac)
            .clamp(0.15, 1.0);
        let w_i = if frac >= 0.999 {
            viewport
        } else {
            (viewport * frac - gap * (1.0 - frac)).max(120.0).min(viewport)
        };
        if i > 0 {
            cursor += gap;
        }
        col_start.push(cursor);
        cursor += w_i;
        col_end.push(cursor);
        col_w.push(w_i);
    }
    let total_w = cursor;

    // Prefer the column containing the currently focused window, falling back to container MRU.
    let mru_idx = state
        .focus
        .window_id
        .and_then(|fwid| {
            container
                .children
                .iter()
                .position(|&ch| child_contains_window(state, ch, fwid))
        })
        .or_else(|| {
            container
                .effective_mru_child()
                .and_then(|m| container.child_index(m))
        })
        .unwrap_or(0);

    let f_start = col_start[mru_idx];
    let f_end = col_end[mru_idx];
    let f_center = (f_start + f_end) * 0.5;
    let max_scroll = (total_w - viewport).max(0.0);
    let prev_scroll = container.scroll_offset;

    let target_scroll = match state.config.niri.center_focused_column {
        NiriCenterFocused::Always => f_center - viewport * 0.5,
        NiriCenterFocused::OnOverflow => {
            if total_w <= viewport + 0.5 {
                0.0
            } else {
                (f_center - viewport * 0.5).clamp(0.0, max_scroll)
            }
        }
        NiriCenterFocused::Never => {
            let mut s = prev_scroll.clamp(0.0, max_scroll);
            if f_start < s {
                s = f_start;
            } else if f_end > s + viewport {
                s = (f_end - viewport).clamp(0.0, max_scroll);
            }
            s
        }
    };

    let scroll_delta = target_scroll - prev_scroll;
    let duration_ms = state.config.niri.animation_duration_ms;

    // Skip scroll animation if any leaf inside this container is currently fullscreen.
    let mut all_leaves = Vec::new();
    for &ch in &container.children {
        collect_leaf_windows(state, ch, &mut all_leaves);
    }
    let has_fullscreen = all_leaves.iter().any(|wid| {
        state
            .windows
            .get(wid)
            .is_some_and(|w| w.is_fullscreen && state.most_recent_window_in_workspace(&w.workspace) == Some(*wid))
    });

    let can_animate = duration_ms > 0 && container.niri_scroll_initialized && !has_fullscreen;

    if let Some(c_mut) = state.containers.get_mut(&cid) {
        c_mut.scroll_offset = target_scroll;
        c_mut.niri_scroll_initialized = true;
    }

    let has_neighbor_neg = has_adjacent_monitor(monitor, all_monitors, orientation, false);
    let has_neighbor_pos = has_adjacent_monitor(monitor, all_monitors, orientation, true);

    if !can_animate {
        for (i, &child) in container.children.iter().enumerate() {
            let s0 = col_start[i] - target_scroll;
            let s1 = col_end[i] - target_scroll;

            let clipped = clip_niri_column_for_seam(
                s0,
                s1,
                viewport,
                i == mru_idx,
                has_neighbor_neg,
                has_neighbor_pos,
            );
            let (phys_s0, phys_w) = clipped.unwrap_or((s0, col_w[i]));
            let visible = clipped.is_some();

            let (child_point, child_w, child_h, child_virtual) = match orientation {
                Orientation::Horizontal => (
                    Point::new(origin.x + phys_s0, origin.y),
                    phys_w.max(1.0),
                    height.max(1.0),
                    Rect::new(origin.x + col_start[i], origin.y, col_w[i], height),
                ),
                Orientation::Vertical => (
                    Point::new(origin.x, origin.y + phys_s0),
                    width.max(1.0),
                    phys_w.max(1.0),
                    Rect::new(origin.x, origin.y + col_start[i], width, col_w[i]),
                ),
            };

            if visible {
                layout_child(
                    state,
                    child,
                    child_point,
                    child_w,
                    child_h,
                    child_virtual,
                    monitor,
                    all_monitors,
                    gaps,
                    None,
                );
            } else {
                let mut leaves = Vec::new();
                collect_leaf_windows(state, child, &mut leaves);
                for wid in leaves {
                    let was_hidden = state.windows.get(&wid).map(|w| w.is_hidden).unwrap_or(true);
                    if let Some(w_mut) = state.windows.get_mut(&wid) {
                        w_mut.is_hidden = true;
                        w_mut.last_applied_physical_rect = None;
                        w_mut.last_applied_virtual_rect = Some(child_virtual);
                    }
                    if !was_hidden && !is_window_in_pending_scroll(state, wid) {
                        state
                            .pending_effects
                            .push(PlatformEffect::HideWindow { window_id: wid });
                    }
                }
            }
        }
        return;
    }

    struct PlannedVisible {
        wid: WindowId,
        from: Rect,
        to: Rect,
        virtual_rect: Rect,
        was_hidden: bool,
        had_prev: bool,
        changed: bool,
    }
    struct PlannedHidden {
        wid: WindowId,
        virtual_rect: Rect,
        offscreen_to: Rect,
        was_hidden: bool,
        prev_rect: Option<Rect>,
        crosses_shared_seam: bool,
    }

    let mut planned_visible: Vec<PlannedVisible> = Vec::new();
    let mut planned_hidden: Vec<PlannedHidden> = Vec::new();

    for (i, &child) in container.children.iter().enumerate() {
        let s0 = col_start[i] - target_scroll;
        let s1 = col_end[i] - target_scroll;

        let clipped = clip_niri_column_for_seam(
            s0,
            s1,
            viewport,
            i == mru_idx,
            has_neighbor_neg,
            has_neighbor_pos,
        );
        let (phys_s0, phys_w) = clipped.unwrap_or((s0, col_w[i]));
        let visible = clipped.is_some();

        let (child_point, child_w, child_h, child_virtual) = match orientation {
            Orientation::Horizontal => (
                Point::new(origin.x + phys_s0, origin.y),
                phys_w.max(1.0),
                height.max(1.0),
                Rect::new(origin.x + col_start[i], origin.y, col_w[i], height),
            ),
            Orientation::Vertical => (
                Point::new(origin.x, origin.y + phys_s0),
                width.max(1.0),
                phys_w.max(1.0),
                Rect::new(origin.x, origin.y + col_start[i], width, col_w[i]),
            ),
        };

        if visible {
            let mut collected: Vec<(WindowId, Rect, Rect)> = Vec::new();
            layout_child(
                state,
                child,
                child_point,
                child_w,
                child_h,
                child_virtual,
                monitor,
                all_monitors,
                gaps,
                Some(&mut collected),
            );
            for (wid, physical, v_rect) in collected {
                let (was_hidden, prev_rect, prev_virtual) = state
                    .windows
                    .get(&wid)
                    .map(|w| {
                        (
                            w.is_hidden,
                            w.last_applied_physical_rect,
                            w.last_applied_virtual_rect,
                        )
                    })
                    .unwrap_or((false, None, None));
                let from = if !was_hidden {
                    prev_rect.unwrap_or_else(|| shift_rect(physical, orientation, scroll_delta))
                } else if let Some(pv) = prev_virtual {
                    shift_rect(pv, orientation, -prev_scroll)
                } else {
                    shift_rect(physical, orientation, scroll_delta)
                };
                let changed = was_hidden
                    || prev_rect.is_some_and(|p| rects_differ(p, physical));
                planned_visible.push(PlannedVisible {
                    wid,
                    from,
                    to: physical,
                    virtual_rect: v_rect,
                    was_hidden,
                    had_prev: prev_rect.is_some(),
                    changed,
                });
            }
        } else {
            let mut leaves = Vec::new();
            collect_leaf_windows(state, child, &mut leaves);
            let crosses_shared_seam =
                (s0 < -1.0 && has_neighbor_neg) || (s1 > viewport + 1.0 && has_neighbor_pos);
            let offscreen_to = Rect::new(child_point.x, child_point.y, child_w, child_h);
            for wid in leaves {
                let (was_hidden, prev_rect) = state
                    .windows
                    .get(&wid)
                    .map(|w| (w.is_hidden, w.last_applied_physical_rect))
                    .unwrap_or((true, None));
                planned_hidden.push(PlannedHidden {
                    wid,
                    virtual_rect: child_virtual,
                    offscreen_to,
                    was_hidden,
                    prev_rect,
                    crosses_shared_seam,
                });
            }
        }
    }

    let any_leaving = planned_hidden.iter().any(|h| !h.was_hidden);
    let any_existing_changed = planned_visible.iter().any(|v| v.changed);
    let should_animate = scroll_delta.abs() > 1.0 || any_existing_changed || any_leaving;

    if should_animate {
        let mut scroll_moves: Vec<ScrollMove> = Vec::with_capacity(planned_visible.len());
        let mut hide_after: Vec<WindowId> = Vec::new();

        for v in planned_visible {
            if let Some(w_mut) = state.windows.get_mut(&v.wid) {
                w_mut.last_applied_virtual_rect = Some(v.virtual_rect);
                w_mut.last_applied_physical_rect = Some(v.to);
                w_mut.is_hidden = false;
            }
            scroll_moves.push(ScrollMove {
                window_id: v.wid,
                from: v.from,
                to: v.to,
                show_first: v.was_hidden,
            });
        }

        for h in planned_hidden {
            if let Some(w_mut) = state.windows.get_mut(&h.wid) {
                w_mut.is_hidden = true;
                w_mut.last_applied_physical_rect = None;
                w_mut.last_applied_virtual_rect = Some(h.virtual_rect);
            }
            if !h.was_hidden {
                if !h.crosses_shared_seam {
                    if let Some(prev) = h.prev_rect {
                        scroll_moves.push(ScrollMove {
                            window_id: h.wid,
                            from: prev,
                            to: h.offscreen_to,
                            show_first: false,
                        });
                        hide_after.push(h.wid);
                        continue;
                    }
                }
                if !is_window_in_pending_scroll(state, h.wid) {
                    state
                        .pending_effects
                        .push(PlatformEffect::HideWindow { window_id: h.wid });
                }
            }
        }

        if !scroll_moves.is_empty() {
            state.pending_effects.push(PlatformEffect::AnimateScroll {
                viewport: monitor.visible_rect,
                moves: scroll_moves,
                hide_after,
                duration_ms,
            });
        }
    } else {
        for v in planned_visible {
            if let Some(w_mut) = state.windows.get_mut(&v.wid) {
                w_mut.last_applied_virtual_rect = Some(v.virtual_rect);
                w_mut.last_applied_physical_rect = Some(v.to);
                w_mut.is_hidden = false;
            }
            if (!v.had_prev || v.was_hidden) && !is_window_in_pending_scroll(state, v.wid) {
                if v.was_hidden {
                    state
                        .pending_effects
                        .push(PlatformEffect::ShowWindow { window_id: v.wid });
                }
                state.pending_effects.push(PlatformEffect::SetWindowRect {
                    window_id: v.wid,
                    rect: v.to,
                });
            }
        }
        for h in planned_hidden {
            if let Some(w_mut) = state.windows.get_mut(&h.wid) {
                w_mut.is_hidden = true;
                w_mut.last_applied_physical_rect = None;
                w_mut.last_applied_virtual_rect = Some(h.virtual_rect);
            }
        }
    }
}

fn rects_differ(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() > 1.0
        || (a.y - b.y).abs() > 1.0
        || (a.width - b.width).abs() > 1.0
        || (a.height - b.height).abs() > 1.0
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
    all_monitors: &[MonitorInfo],
    gaps: ResolvedGaps,
    mut scroll_collect: Option<&mut Vec<(WindowId, Rect, Rect)>>,
) {
    match child {
        TilingChild::Container(sub_id) => {
            layout_container(
                state,
                sub_id,
                point,
                width,
                height,
                virtual_rect,
                monitor,
                all_monitors,
                gaps,
                scroll_collect,
            );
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

            if let Some(ref mut collected) = scroll_collect {
                if !is_fs {
                    collected.push((wid, physical, virtual_rect));
                    return;
                }
            }

            if let Some(w_mut) = state.windows.get_mut(&wid) {
                w_mut.last_applied_virtual_rect = Some(virtual_rect);
                w_mut.last_applied_physical_rect = if is_fs { None } else { Some(physical) };
                if !is_fs {
                    w_mut.is_fullscreen = false;
                }
                w_mut.is_hidden = false;
            }

            if is_window_in_pending_scroll(state, wid) {
                return;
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
                let proj_w = cur_rect
                    .width
                    .min(target_monitor.visible_rect.width)
                    .max(1.0);
                let proj_h = cur_rect
                    .height
                    .min(target_monitor.visible_rect.height)
                    .max(1.0);
                let clamped_x = raw_x.clamp(
                    target_monitor.visible_rect.min_x(),
                    (target_monitor.visible_rect.max_x() - proj_w)
                        .max(target_monitor.visible_rect.min_x()),
                );
                let clamped_y = raw_y.clamp(
                    target_monitor.visible_rect.min_y(),
                    (target_monitor.visible_rect.max_y() - proj_h)
                        .max(target_monitor.visible_rect.min_y()),
                );
                Rect::new(clamped_x, clamped_y, proj_w, proj_h)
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
        } else if w.is_hidden {
            state.pending_effects.push(PlatformEffect::SetWindowRect {
                window_id: wid,
                rect: cur_rect,
            });
        }
    }
}
