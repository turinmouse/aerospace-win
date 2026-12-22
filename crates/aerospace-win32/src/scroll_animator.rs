use crate::border::BorderSyncHandle;
use crate::windows_api::{
    dwm_border_insets_for_hwnd, hwnd_from_id, offscreen_park_x, show_window,
};
use aerospace_core::model::{Rect, WindowId};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmFlush, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail,
    DwmSetWindowAttribute, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DefWindowProcW, DeferWindowPos, DestroyWindow,
    DispatchMessageW, EndDeferWindowPos, GetWindowRect, IsWindow, IsZoomed, PeekMessageW,
    RegisterClassW, SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage, HWND_TOPMOST, MSG,
    PM_REMOVE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE,
    SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const HANDOFF_TIMEOUT_MS: u64 = 140;
const PRE_RESIZE_TIMEOUT_MS: u64 = 60;
const SPRING_OMEGA: f64 = 6.5;

#[derive(Debug, Clone)]
pub struct ScrollAnimItem {
    pub window_id: WindowId,
    pub from: Rect,
    pub to: Rect,
    pub show_first: bool,
    pub already_parked: bool,
}

#[derive(Debug, Clone)]
struct PendingBatch {
    viewport: Rect,
    moves: Vec<ScrollAnimItem>,
    hide_after: Vec<WindowId>,
    focused_window: Option<WindowId>,
    duration_ms: u32,
}

#[derive(Default)]
struct SharedScrollState {
    pending: Option<PendingBatch>,
    cancel_ids: HashSet<WindowId>,
    cancel_all: bool,
    shutdown: bool,
}

struct ActiveThumbAnim {
    thumb: isize,
    src_size: (i32, i32),
    border_thumb: isize,
    border_src_size: (i32, i32),
    start: Rect,
    current: Rect,
    target: Rect,
    insets: (i32, i32, i32, i32),
    hide_on_finish: bool,
    parked: bool,
    resized: bool,
}

unsafe fn unregister_anim_thumbs(anim: &mut ActiveThumbAnim) {
    if anim.border_thumb != 0 {
        let _ = DwmUnregisterThumbnail(anim.border_thumb);
        anim.border_thumb = 0;
    }
    if anim.thumb != 0 {
        let _ = DwmUnregisterThumbnail(anim.thumb);
        anim.thumb = 0;
    }
}

struct WindowRestore {
    hwnd: HWND,
    rect: Rect,
    insets: (i32, i32, i32, i32),
    include_size: bool,
}

#[derive(Debug, Clone, Copy)]
enum AnimatorPhase {
    Idle,
    Animating {
        start: Instant,
        duration: Duration,
    },
    Handoff {
        started: Instant,
        arrived_flushes: u8,
    },
}

/// 120Hz DWM-Thumbnail GPU-composited scroll animator for Niri layout.
///
/// Registers live hardware-accelerated DWM thumbnails (`DwmRegisterThumbnail`) of all sliding
/// columns onto a transparent sheet-of-glass overlay matching the monitor viewport, parks real
/// windows off-screen asynchronously (`SWP_ASYNCWINDOWPOS`) without `SW_HIDE` so their GPU
/// surfaces (including native `DWMWA_BORDER_COLOR` frames) stay warm, and performs a non-blocking
/// interruptible handoff on arrival.
pub struct ScrollAnimator {
    signal: Arc<(Mutex<SharedScrollState>, Condvar)>,
}

impl ScrollAnimator {
    pub fn start(border_sync: Option<BorderSyncHandle>) -> Self {
        let signal = Arc::new((Mutex::new(SharedScrollState::default()), Condvar::new()));
        let bg = Arc::clone(&signal);
        thread::spawn(move || unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            run_dwm_thumbnail_loop(bg, border_sync);
        });
        Self { signal }
    }

    pub fn animate(
        &self,
        viewport: Rect,
        moves: Vec<ScrollAnimItem>,
        hide_after: Vec<WindowId>,
        focused_window: Option<WindowId>,
        duration_ms: u32,
    ) {
        if moves.is_empty() {
            return;
        }
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            for m in &moves {
                guard.cancel_ids.remove(&m.window_id);
            }
            guard.cancel_all = false;
            guard.pending = Some(PendingBatch {
                viewport,
                moves,
                hide_after,
                focused_window,
                duration_ms,
            });
            cvar.notify_one();
        }
    }

    pub fn cancel_window(&self, wid: WindowId) {
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            guard.cancel_ids.insert(wid);
            if let Some(ref mut pending) = guard.pending {
                pending.moves.retain(|m| m.window_id != wid);
                pending.hide_after.retain(|&id| id != wid);
            }
            cvar.notify_one();
        }
    }

    pub fn cancel_all(&self) {
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            guard.cancel_all = true;
            guard.pending = None;
            guard.cancel_ids.clear();
            cvar.notify_one();
        }
    }

    pub fn shutdown(&self) {
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            guard.pending = None;
            cvar.notify_one();
        }
    }
}

impl Drop for ScrollAnimator {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Normalized critically-damped spring curve (`v(0) = 0`, zero overshoot, gentle deceleration)
/// matching Windows Fluent / Niri motion without a harsh initial jump.
pub fn niri_ease_out(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    let num = 1.0 - (1.0 + SPRING_OMEGA * clamped) * (-SPRING_OMEGA * clamped).exp();
    let den = 1.0 - (1.0 + SPRING_OMEGA) * (-SPRING_OMEGA).exp();
    (num / den).clamp(0.0, 1.0)
}

/// Computes exact viewport-clipped destination & source rects for a DWM thumbnail.
///
/// Uses integer 1:1 pixel mapping whenever the window is translating or shrinking (zero bilinear
/// text shimmer and zero text squishing), and shifts `rcSource` by `(insets.0, insets.1)` because
/// `DWM_TNP_RECTSOURCE` originates at the raw window rect while `DwmQueryThumbnailSourceSize`
/// returns the visible extended-frame size.
pub fn compute_clipped_thumbnail_rects(
    viewport: Rect,
    window_rect: Rect,
    src_size: (i32, i32),
    insets: (i32, i32, i32, i32),
) -> Option<(RECT, Option<RECT>)> {
    let vw = viewport.width.round().max(1.0) as i32;
    let vh = viewport.height.round().max(1.0) as i32;
    let win_l = (window_rect.x - viewport.x).round() as i32;
    let win_t = (window_rect.y - viewport.y).round() as i32;
    let win_w = window_rect.width.round().max(1.0) as i32;
    let win_h = window_rect.height.round().max(1.0) as i32;
    let win_r = win_l + win_w;
    let win_b = win_t + win_h;

    if win_r <= 0 || win_l >= vw || win_b <= 0 || win_t >= vh {
        return None;
    }

    let dst_l = win_l.clamp(0, vw);
    let dst_t = win_t.clamp(0, vh);
    let dst_r = win_r.clamp(dst_l + 1, vw.max(dst_l + 1));
    let dst_b = win_b.clamp(dst_t + 1, vh.max(dst_t + 1));
    let rc_dst = RECT {
        left: dst_l,
        top: dst_t,
        right: dst_r,
        bottom: dst_b,
    };

    let (sw, sh) = src_size;
    if sw <= 0 || sh <= 0 {
        return Some((rc_dst, None));
    }

    let (bl, bt, _, _) = insets;
    let (src_l, src_r) = if win_w <= sw {
        // Exact 1:1 integer pixel copy (clips cleanly without stretching when sliding or shrinking).
        let l = (dst_l - win_l).clamp(0, sw - 1);
        let r = (dst_r - win_l).clamp(l + 1, sw);
        (bl + l, bl + r)
    } else {
        let u0 = ((dst_l - win_l) as f64 / win_w as f64).clamp(0.0, 1.0);
        let u1 = ((dst_r - win_l) as f64 / win_w as f64).clamp(0.0, 1.0);
        let l = (u0 * sw as f64).round() as i32;
        let r = ((u1 * sw as f64).round() as i32).clamp(l + 1, sw.max(l + 1));
        (bl + l, bl + r)
    };

    let (src_t, src_b) = if win_h <= sh {
        let t = (dst_t - win_t).clamp(0, sh - 1);
        let b = (dst_b - win_t).clamp(t + 1, sh);
        (bt + t, bt + b)
    } else {
        let v0 = ((dst_t - win_t) as f64 / win_h as f64).clamp(0.0, 1.0);
        let v1 = ((dst_b - win_t) as f64 / win_h as f64).clamp(0.0, 1.0);
        let t = (v0 * sh as f64).round() as i32;
        let b = ((v1 * sh as f64).round() as i32).clamp(t + 1, sh.max(t + 1));
        (bt + t, bt + b)
    };

    let rc_src = RECT {
        left: src_l,
        top: src_t,
        right: src_r,
        bottom: src_b,
    };

    Some((rc_dst, Some(rc_src)))
}

unsafe extern "system" fn scroll_overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn create_overlay_window() -> Option<HWND> {
    let hinstance = GetModuleHandleW(None).unwrap_or_default();
    let class_name = w!("AeroSpaceWinScrollOverlay");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(scroll_overlay_wnd_proc),
        hInstance: hinstance.into(),
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        lpszClassName: class_name,
        ..Default::default()
    };
    RegisterClassW(&wc);

    let Ok(hwnd) = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class_name,
        w!("AeroSpaceScrollOverlay"),
        WS_POPUP,
        0,
        0,
        1,
        1,
        None,
        None,
        hinstance,
        None,
    ) else {
        tracing::error!("Failed to create DWM thumbnail scroll overlay window");
        return None;
    };

    let disable_anim = BOOL(1);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_TRANSITIONS_FORCEDISABLED,
        &disable_anim as *const BOOL as *const c_void,
        size_of::<BOOL>() as u32,
    );
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    Some(hwnd)
}

unsafe fn pump_overlay_messages(hwnd: HWND) {
    let mut msg = MSG::default();
    while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe fn run_dwm_thumbnail_loop(
    signal: Arc<(Mutex<SharedScrollState>, Condvar)>,
    border_sync: Option<BorderSyncHandle>,
) {
    let Some(overlay) = create_overlay_window() else {
        return;
    };

    let (lock, cvar) = &*signal;
    let mut active: HashMap<WindowId, ActiveThumbAnim> = HashMap::new();
    let mut overlay_visible = false;
    let mut overlay_viewport: Option<Rect> = None;
    let mut viewport = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut phase = AnimatorPhase::Idle;

    'outer: loop {
        let (incoming, cancels, cancel_all) = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break 'outer,
            };
            while matches!(phase, AnimatorPhase::Idle)
                && guard.pending.is_none()
                && !guard.cancel_all
                && guard.cancel_ids.is_empty()
                && !guard.shutdown
            {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => break 'outer,
                };
            }
            if guard.shutdown {
                break 'outer;
            }
            let pending = guard.pending.take();
            let ca = guard.cancel_all;
            guard.cancel_all = false;
            let cids = std::mem::take(&mut guard.cancel_ids);
            (pending, cids, ca)
        };

        if cancel_all {
            restore_and_teardown(overlay, &mut active, &mut overlay_visible, false);
            if let Some(ref bs) = border_sync {
                bs.set_animating_off();
            }
            phase = AnimatorPhase::Idle;
        } else if !cancels.is_empty() {
            for wid in cancels {
                if let Some(mut anim) = active.remove(&wid) {
                    unregister_anim_thumbs(&mut anim);
                }
            }
            if active.is_empty() {
                if let Some(ref bs) = border_sync {
                    bs.finish_animation_and_wait(Duration::from_millis(25));
                }
                if overlay_visible {
                    let _ = ShowWindow(overlay, SW_HIDE);
                    overlay_visible = false;
                }
                phase = AnimatorPhase::Idle;
            }
        }

        if let Some(batch) = incoming {
            viewport = batch.viewport;
            let focused_window = batch.focused_window;
            let hide_set: HashSet<WindowId> = batch.hide_after.into_iter().collect();
            let incoming_ids_vec: Vec<WindowId> =
                batch.moves.iter().map(|m| m.window_id).collect();
            let incoming_ids: HashSet<WindowId> = incoming_ids_vec.iter().copied().collect();
            let park_x = offscreen_park_x();

            let border_hwnds = border_sync
                .as_ref()
                .map(|bs| {
                    bs.prepare_animation_and_get_hwnds(
                        &incoming_ids_vec,
                        Duration::from_millis(25),
                    )
                })
                .unwrap_or_default();

            let stale_ids: Vec<WindowId> = active
                .keys()
                .copied()
                .filter(|wid| !incoming_ids.contains(wid))
                .collect();
            let mut stale_restores: Vec<WindowRestore> = Vec::new();
            for wid in stale_ids {
                if let Some(mut stale) = active.remove(&wid) {
                    unregister_anim_thumbs(&mut stale);
                    if !stale.hide_on_finish && stale.parked {
                        let hwnd = hwnd_from_id(wid);
                        if IsWindow(hwnd).as_bool() {
                            stale_restores.push(WindowRestore {
                                hwnd,
                                rect: stale.target,
                                insets: stale.insets,
                                include_size: stale.resized,
                            });
                        }
                    }
                }
            }
            if !stale_restores.is_empty() {
                batch_move_windows_async(&stale_restores);
            }

            if overlay_viewport != Some(viewport) || !overlay_visible {
                let _ = SetWindowPos(
                    overlay,
                    HWND_TOPMOST,
                    viewport.x.round() as i32,
                    viewport.y.round() as i32,
                    viewport.width.round().max(1.0) as i32,
                    viewport.height.round().max(1.0) as i32,
                    SWP_NOACTIVATE,
                );
                overlay_viewport = Some(viewport);
            }

            let mut ordered_moves = batch.moves;
            if let Some(fwid) = focused_window {
                if let Some(pos) = ordered_moves.iter().position(|m| m.window_id == fwid) {
                    let focused_item = ordered_moves.remove(pos);
                    ordered_moves.push(focused_item);
                }
            }

            let mut next_active: HashMap<WindowId, ActiveThumbAnim> =
                HashMap::with_capacity(ordered_moves.len());
            let mut to_park: Vec<WindowRestore> = Vec::new();

            for m in ordered_moves {
                let hwnd = hwnd_from_id(m.window_id);
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }

                let hide_on_finish = hide_set.contains(&m.window_id);
                if let Some(mut prev) = active.remove(&m.window_id) {
                    let start = prev.current;
                    let resize_needed = needs_resize(hwnd, m.to, prev.insets);
                    if resize_needed {
                        prev.resized = true;
                    }
                    prev.start = start;
                    prev.current = start;
                    prev.target = m.to;
                    prev.hide_on_finish = hide_on_finish;
                    let resize_now = resize_needed;
                    if !prev.parked || resize_now {
                        to_park.push(WindowRestore {
                            hwnd,
                            rect: Rect::new(park_x as f64, m.to.y, m.to.width, m.to.height),
                            insets: prev.insets,
                            include_size: resize_now,
                        });
                        prev.parked = true;
                    }
                    update_thumb_rect(
                        prev.thumb,
                        viewport,
                        start,
                        &mut prev.src_size,
                        prev.insets,
                        resize_now,
                    );
                    if prev.resized {
                        if prev.border_thumb != 0 {
                            let _ = DwmUnregisterThumbnail(prev.border_thumb);
                            prev.border_thumb = 0;
                        }
                    } else {
                        if prev.border_thumb == 0 {
                            if let Some(&(bhwnd, bw, bh)) = border_hwnds.get(&m.window_id) {
                                if (bw - m.to.width.round() as i32).abs() <= 4
                                    && (bh - m.to.height.round() as i32).abs() <= 4
                                {
                                    prev.border_thumb = DwmRegisterThumbnail(
                                        overlay,
                                        HWND(bhwnd as *mut c_void),
                                    )
                                    .unwrap_or(0);
                                    prev.border_src_size = (bw, bh);
                                }
                            }
                        }
                        if prev.border_thumb != 0 {
                            update_thumb_rect(
                                prev.border_thumb,
                                viewport,
                                start,
                                &mut prev.border_src_size,
                                (0, 0, 0, 0),
                                false,
                            );
                        }
                    }
                    next_active.insert(m.window_id, prev);
                } else {
                    let insets = dwm_border_insets_for_hwnd(hwnd);
                    let start = m.from;
                    let mut parked = m.already_parked;
                    let mut resized = false;
                    if m.show_first {
                        let parked_rect =
                            Rect::new(park_x as f64, m.to.y, m.to.width, m.to.height);
                        apply_rect_async(hwnd, parked_rect, insets);
                        show_window(m.window_id);
                        parked = true;
                        resized = true;
                    } else if needs_resize(hwnd, m.to, insets) {
                        resized = true;
                    }

                    let thumb = DwmRegisterThumbnail(overlay, hwnd).unwrap_or(0);
                    let mut src_size = if thumb != 0 {
                        query_thumb_size(thumb)
                    } else {
                        (0, 0)
                    };
                    let resize_now = resized && !m.show_first;
                    if thumb != 0 {
                        update_thumb_rect(thumb, viewport, start, &mut src_size, insets, resize_now);
                    }

                    let mut border_thumb = 0isize;
                    let mut border_src_size = (0i32, 0i32);
                    if !resized {
                        if let Some(&(bhwnd, bw, bh)) = border_hwnds.get(&m.window_id) {
                            if (bw - m.to.width.round() as i32).abs() <= 4
                                && (bh - m.to.height.round() as i32).abs() <= 4
                            {
                                border_thumb = DwmRegisterThumbnail(
                                    overlay,
                                    HWND(bhwnd as *mut c_void),
                                )
                                .unwrap_or(0);
                                border_src_size = (bw, bh);
                                if border_thumb != 0 {
                                    update_thumb_rect(
                                        border_thumb,
                                        viewport,
                                        start,
                                        &mut border_src_size,
                                        (0, 0, 0, 0),
                                        false,
                                    );
                                }
                            }
                        }
                    }

                    if !parked || resize_now {
                        to_park.push(WindowRestore {
                            hwnd,
                            rect: Rect::new(park_x as f64, m.to.y, m.to.width, m.to.height),
                            insets,
                            include_size: resize_now,
                        });
                        parked = true;
                    }
                    next_active.insert(
                        m.window_id,
                        ActiveThumbAnim {
                            thumb,
                            src_size,
                            border_thumb,
                            border_src_size,
                            start,
                            current: start,
                            target: m.to,
                            insets,
                            hide_on_finish,
                            parked,
                            resized,
                        },
                    );
                }
            }

            active = next_active;

            if active.is_empty() {
                if let Some(ref bs) = border_sync {
                    bs.set_animating_off();
                }
                if overlay_visible {
                    let _ = ShowWindow(overlay, SW_HIDE);
                    overlay_visible = false;
                }
                phase = AnimatorPhase::Idle;
                continue;
            }

            if !overlay_visible {
                let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
                pump_overlay_messages(overlay);
                overlay_visible = true;
                // Wait 1 VSync so GPU thumbnails cover the real windows before parking them.
                let _ = DwmFlush();
            }

            if let Some(ref bs) = border_sync {
                bs.park_borders_for_animation();
            }

            if !to_park.is_empty() && !has_interrupting_work(lock) {
                batch_move_windows_async(&to_park);
                for _ in 0..4 {
                    if has_interrupting_work(lock) || all_parked_offscreen(&to_park, park_x) {
                        break;
                    }
                    let _ = DwmFlush();
                }
            }

            // Wait briefly for resized windows (VS Code, Antigravity, Apple Music, etc.) to commit
            // their reflowed GPU frame at `target` size before starting the slide, eliminating the
            // end-of-animation text re-wrap / sidebar jump.
            let any_pre_resized = active.values().any(|a| !a.hide_on_finish && a.resized && a.thumb != 0);
            if any_pre_resized && !has_interrupting_work(lock) {
                wait_for_resized_thumbs_ready(lock, &mut active, Duration::from_millis(PRE_RESIZE_TIMEOUT_MS));
            }

            let anim_start = Instant::now();
            let anim_duration = Duration::from_millis(batch.duration_ms.clamp(30, 1000) as u64);
            phase = AnimatorPhase::Animating {
                start: anim_start,
                duration: anim_duration,
            };
        }

        match phase {
            AnimatorPhase::Idle => continue,
            AnimatorPhase::Animating { start, duration } => {
                pump_overlay_messages(overlay);

                let elapsed = start.elapsed().as_secs_f64();
                let dur = duration.as_secs_f64().max(0.01);
                let t = (elapsed / dur).clamp(0.0, 1.0);
                let e = niri_ease_out(t);

                for anim in active.values_mut() {
                    anim.current.x = anim.start.x + (anim.target.x - anim.start.x) * e;
                    anim.current.y = anim.start.y + (anim.target.y - anim.start.y) * e;
                    anim.current.width =
                        (anim.start.width + (anim.target.width - anim.start.width) * e).max(1.0);
                    anim.current.height =
                        (anim.start.height + (anim.target.height - anim.start.height) * e).max(1.0);
                    if anim.thumb != 0 {
                        update_thumb_rect(
                            anim.thumb,
                            viewport,
                            anim.current,
                            &mut anim.src_size,
                            anim.insets,
                            anim.resized,
                        );
                    }
                    if anim.border_thumb != 0 {
                        update_thumb_rect(
                            anim.border_thumb,
                            viewport,
                            anim.current,
                            &mut anim.border_src_size,
                            (0, 0, 0, 0),
                            false,
                        );
                    }
                }

                if t >= 1.0 {
                    if !has_interrupting_work(lock) {
                        let mut restores: Vec<WindowRestore> = Vec::new();
                        for (&wid, anim) in active.iter_mut() {
                            if !anim.hide_on_finish {
                                let hwnd = hwnd_from_id(wid);
                                if IsWindow(hwnd).as_bool() {
                                    let still_needs_resize = anim.resized
                                        && needs_resize(hwnd, anim.target, anim.insets);
                                    restores.push(WindowRestore {
                                        hwnd,
                                        rect: anim.target,
                                        insets: anim.insets,
                                        include_size: still_needs_resize,
                                    });
                                }
                                anim.parked = false;
                            }
                        }
                        if !restores.is_empty() {
                            batch_move_windows_async(&restores);
                        }
                        phase = AnimatorPhase::Handoff {
                            started: Instant::now(),
                            arrived_flushes: 0,
                        };
                        let _ = DwmFlush();
                    }
                } else {
                    let _ = DwmFlush();
                }
            }
            AnimatorPhase::Handoff {
                started,
                mut arrived_flushes,
            } => {
                pump_overlay_messages(overlay);

                let arrived = all_visible_windows_arrived(&active)
                    || started.elapsed() >= Duration::from_millis(HANDOFF_TIMEOUT_MS);

                if arrived {
                    arrived_flushes += 1;
                }

                let any_resized = active.values().any(|a| !a.hide_on_finish && a.resized);
                let required_flushes = if any_resized { 3 } else { 2 };

                if arrived_flushes >= required_flushes {
                    if let Some(ref bs) = border_sync {
                        bs.finish_animation_and_wait(Duration::from_millis(30));
                    }
                    if overlay_visible {
                        let _ = ShowWindow(overlay, SW_HIDE);
                        overlay_visible = false;
                    }
                    for anim in active.values_mut() {
                        unregister_anim_thumbs(anim);
                    }
                    active.clear();
                    phase = AnimatorPhase::Idle;
                } else {
                    phase = AnimatorPhase::Handoff {
                        started,
                        arrived_flushes,
                    };
                    let _ = DwmFlush();
                }
            }
        }
    }

    restore_and_teardown(overlay, &mut active, &mut overlay_visible, true);
    if let Some(ref bs) = border_sync {
        bs.set_animating_off();
    }
    let _ = DestroyWindow(overlay);
}

unsafe fn wait_for_resized_thumbs_ready(
    lock: &Mutex<SharedScrollState>,
    active: &mut HashMap<WindowId, ActiveThumbAnim>,
    timeout: Duration,
) {
    let initial: HashMap<WindowId, (i32, i32)> = active
        .iter()
        .filter(|(_, a)| !a.hide_on_finish && a.resized && a.thumb != 0)
        .map(|(&wid, a)| (wid, a.src_size))
        .collect();
    let mut stable_counts: HashMap<WindowId, ((i32, i32), u8)> = HashMap::new();
    let started = Instant::now();

    while started.elapsed() < timeout && !has_interrupting_work(lock) {
        let mut all_ready = true;
        for (&wid, anim) in active.iter_mut() {
            if anim.hide_on_finish || !anim.resized || anim.thumb == 0 {
                continue;
            }
            let fresh = query_thumb_size(anim.thumb);
            if fresh.0 <= 0 || fresh.1 <= 0 {
                all_ready = false;
                continue;
            }
            anim.src_size = fresh;
            let want_w = anim.target.width.round() as i32;
            let want_h = anim.target.height.round() as i32;
            if (fresh.0 - want_w).abs() <= 4 && (fresh.1 - want_h).abs() <= 4 {
                continue;
            }
            // Handle apps that clamp to a minimum width/height (e.g. Apple Music): if the
            // committed thumbnail size changed from its initial size and stayed identical for
            // 2 consecutive VSyncs, treat the reflow as settled rather than burning the timeout.
            let orig = initial.get(&wid).copied().unwrap_or((0, 0));
            if (fresh.0 - orig.0).abs() > 4 || (fresh.1 - orig.1).abs() > 4 {
                let entry = stable_counts.entry(wid).or_insert((fresh, 0));
                if entry.0 == fresh {
                    entry.1 = entry.1.saturating_add(1);
                } else {
                    *entry = (fresh, 1);
                }
                if entry.1 >= 2 {
                    continue;
                }
            }
            all_ready = false;
        }
        if all_ready {
            // One extra VSync so the app's freshly resized swapchain presents cleanly.
            let _ = DwmFlush();
            break;
        }
        let _ = DwmFlush();
    }
}

unsafe fn all_parked_offscreen(items: &[WindowRestore], park_x: i32) -> bool {
    for item in items {
        if !IsWindow(item.hwnd).as_bool() {
            continue;
        }
        let mut raw = RECT::default();
        if GetWindowRect(item.hwnd, &mut raw).is_ok() && raw.left < park_x - 300 {
            return false;
        }
    }
    true
}

unsafe fn all_visible_windows_arrived(active: &HashMap<WindowId, ActiveThumbAnim>) -> bool {
    for (&wid, anim) in active {
        if anim.hide_on_finish {
            continue;
        }
        let hwnd = hwnd_from_id(wid);
        if !IsWindow(hwnd).as_bool() {
            continue;
        }
        let mut raw = RECT::default();
        if GetWindowRect(hwnd, &mut raw).is_err() {
            continue;
        }
        let (bl, bt, br, bb) = anim.insets;
        let want_x = anim.target.x.round() as i32 - bl;
        let want_y = anim.target.y.round() as i32 - bt;
        if (raw.left - want_x).abs() > 2 || (raw.top - want_y).abs() > 2 {
            return false;
        }
        if anim.resized {
            let want_w = (anim.target.width.round() as i32 + bl + br).max(1);
            let want_h = (anim.target.height.round() as i32 + bt + bb).max(1);
            if ((raw.right - raw.left) - want_w).abs() > 4
                || ((raw.bottom - raw.top) - want_h).abs() > 4
            {
                return false;
            }
            if anim.thumb != 0 {
                let (tw, th) = query_thumb_size(anim.thumb);
                let want_vis_w = anim.target.width.round() as i32;
                let want_vis_h = anim.target.height.round() as i32;
                if tw > 0
                    && th > 0
                    && ((tw - want_vis_w).abs() > 4 || (th - want_vis_h).abs() > 4)
                {
                    return false;
                }
            }
        }
    }
    true
}

unsafe fn batch_move_windows_async(items: &[WindowRestore]) {
    if items.is_empty() {
        return;
    }
    if let Ok(mut hdwp) = BeginDeferWindowPos(items.len() as i32) {
        let mut ok = true;
        for item in items {
            let (bl, bt, br, bb) = item.insets;
            let x = item.rect.x.round() as i32 - bl;
            let y = item.rect.y.round() as i32 - bt;
            let (w, h, flags) = if item.include_size {
                (
                    (item.rect.width.round() as i32 + bl + br).max(1),
                    (item.rect.height.round() as i32 + bt + bb).max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                )
            } else {
                (
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                )
            };
            match DeferWindowPos(
                hdwp,
                item.hwnd,
                HWND(std::ptr::null_mut()),
                x,
                y,
                w,
                h,
                flags,
            ) {
                Ok(next) => hdwp = next,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && EndDeferWindowPos(hdwp).is_ok() {
            return;
        }
    }
    for item in items {
        if item.include_size {
            apply_rect_async(item.hwnd, item.rect, item.insets);
        } else {
            let x = item.rect.x.round() as i32 - item.insets.0;
            let y = item.rect.y.round() as i32 - item.insets.1;
            let _ = SetWindowPos(
                item.hwnd,
                HWND(std::ptr::null_mut()),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

unsafe fn restore_and_teardown(
    overlay: HWND,
    active: &mut HashMap<WindowId, ActiveThumbAnim>,
    overlay_visible: &mut bool,
    restore_parked: bool,
) {
    let mut restores = Vec::new();
    for (&wid, anim) in active.iter() {
        if restore_parked && anim.parked && !anim.hide_on_finish {
            let hwnd = hwnd_from_id(wid);
            if IsWindow(hwnd).as_bool() {
                restores.push(WindowRestore {
                    hwnd,
                    rect: anim.target,
                    insets: anim.insets,
                    include_size: anim.resized,
                });
            }
        }
    }
    if !restores.is_empty() {
        batch_move_windows_async(&restores);
    }
    if *overlay_visible {
        let _ = ShowWindow(overlay, SW_HIDE);
        *overlay_visible = false;
    }
    for anim in active.values_mut() {
        unregister_anim_thumbs(anim);
    }
    active.clear();
}

unsafe fn query_thumb_size(thumb: isize) -> (i32, i32) {
    if let Ok(sz) = DwmQueryThumbnailSourceSize(thumb) {
        if sz.cx > 0 && sz.cy > 0 {
            return (sz.cx, sz.cy);
        }
    }
    (0, 0)
}

unsafe fn update_thumb_rect(
    thumb: isize,
    viewport: Rect,
    window_rect: Rect,
    src_size: &mut (i32, i32),
    insets: (i32, i32, i32, i32),
    refresh_src_size: bool,
) {
    if refresh_src_size || src_size.0 <= 0 || src_size.1 <= 0 {
        let fresh = query_thumb_size(thumb);
        if fresh.0 > 0 && fresh.1 > 0 {
            *src_size = fresh;
        }
    }
    let props = match compute_clipped_thumbnail_rects(viewport, window_rect, *src_size, insets) {
        Some((rc_dst, Some(rc_src))) => DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY,
            rcDestination: rc_dst,
            rcSource: rc_src,
            opacity: 255,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
        },
        Some((rc_dst, None)) => DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: rc_dst,
            rcSource: RECT::default(),
            opacity: 255,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
        },
        None => DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE,
            rcDestination: RECT::default(),
            rcSource: RECT::default(),
            opacity: 255,
            fVisible: BOOL(0),
            fSourceClientAreaOnly: BOOL(0),
        },
    };
    let _ = DwmUpdateThumbnailProperties(thumb, &props);
}

fn has_interrupting_work(lock: &Mutex<SharedScrollState>) -> bool {
    lock.lock()
        .map(|g| g.shutdown || g.cancel_all || g.pending.is_some())
        .unwrap_or(true)
}

unsafe fn needs_resize(hwnd: HWND, target: Rect, insets: (i32, i32, i32, i32)) -> bool {
    let mut raw = RECT::default();
    if GetWindowRect(hwnd, &mut raw).is_err() {
        return true;
    }
    let (bl, bt, br, bb) = insets;
    let cur_w = raw.right - raw.left;
    let cur_h = raw.bottom - raw.top;
    let want_w = (target.width.round() as i32 + bl + br).max(1);
    let want_h = (target.height.round() as i32 + bt + bb).max(1);
    (cur_w - want_w).abs() > 2 || (cur_h - want_h).abs() > 2
}

unsafe fn apply_rect_async(hwnd: HWND, rect: Rect, insets: (i32, i32, i32, i32)) {
    let (bl, bt, br, bb) = insets;
    let x = rect.x.round() as i32 - bl;
    let y = rect.y.round() as i32 - bt;
    let w = (rect.width.round() as i32 + bl + br).max(1);
    let h = (rect.height.round() as i32 + bt + bb).max(1);
    let _ = SetWindowPos(
        hwnd,
        HWND(std::ptr::null_mut()),
        x,
        y,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
    );
}
