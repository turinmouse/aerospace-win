use crate::border::BorderSyncHandle;
use crate::windows_api::{dwm_border_insets_for_hwnd, hide_window, hwnd_from_id, show_window};
use aerospace_core::model::{Rect, WindowId};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, IsWindow, IsZoomed, SetWindowPos,
    ShowWindow, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
};

#[derive(Debug, Clone)]
pub struct ScrollAnimItem {
    pub window_id: WindowId,
    pub from: Rect,
    pub to: Rect,
    pub show_first: bool,
}

#[derive(Debug, Clone)]
struct PendingBatch {
    moves: Vec<ScrollAnimItem>,
    hide_after: Vec<WindowId>,
    duration_ms: u32,
}

#[derive(Default)]
struct SharedScrollState {
    pending: Option<PendingBatch>,
    cancel_ids: HashSet<WindowId>,
    cancel_all: bool,
    shutdown: bool,
}

struct ActiveWindowAnim {
    start: Rect,
    current: Rect,
    target: Rect,
    insets: (i32, i32, i32, i32),
    hide_on_finish: bool,
}

/// 120Hz DWM VSync-locked pure-translation (`SWP_NOSIZE`) window scroll animator for Niri layout.
/// Uses `BeginDeferWindowPos` / `DeferWindowPos` / `EndDeferWindowPos` so all visible columns slide
/// together without triggering app layout reflow or swapchain resize.
pub struct ScrollAnimator {
    signal: Arc<(Mutex<SharedScrollState>, Condvar)>,
}

impl ScrollAnimator {
    pub fn start(border_sync: Option<BorderSyncHandle>) -> Self {
        let signal = Arc::new((Mutex::new(SharedScrollState::default()), Condvar::new()));
        let bg = Arc::clone(&signal);
        thread::spawn(move || unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            run_scroll_loop(bg, border_sync);
        });
        Self { signal }
    }

    pub fn animate(
        &self,
        moves: Vec<ScrollAnimItem>,
        hide_after: Vec<WindowId>,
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
                moves,
                hide_after,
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

/// Cubic ease-out matching Niri's brisk launch and gentle landing.
pub fn niri_ease_out(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

unsafe fn run_scroll_loop(
    signal: Arc<(Mutex<SharedScrollState>, Condvar)>,
    border_sync: Option<BorderSyncHandle>,
) {
    let (lock, cvar) = &*signal;
    let mut active: HashMap<WindowId, ActiveWindowAnim> = HashMap::new();
    let mut anim_start = Instant::now();
    let mut anim_duration = Duration::from_millis(180);

    'outer: loop {
        let (incoming, cancels, cancel_all) = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break 'outer,
            };
            while active.is_empty()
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
            active.clear();
        } else if !cancels.is_empty() {
            for wid in cancels {
                active.remove(&wid);
            }
        }

        if let Some(batch) = incoming {
            let hide_set: HashSet<WindowId> = batch.hide_after.into_iter().collect();
            let incoming_ids: HashSet<WindowId> = batch.moves.iter().map(|m| m.window_id).collect();

            // Finish hiding any previously exiting window not referenced by the new batch.
            let stale_hides: Vec<WindowId> = active
                .iter()
                .filter(|(wid, a)| a.hide_on_finish && !incoming_ids.contains(wid))
                .map(|(wid, _)| *wid)
                .collect();
            for wid in stale_hides {
                active.remove(&wid);
                hide_window(wid);
            }

            let mut next_active: HashMap<WindowId, ActiveWindowAnim> =
                HashMap::with_capacity(batch.moves.len());

            for m in batch.moves {
                let hwnd = hwnd_from_id(m.window_id);
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }

                let hide_on_finish = hide_set.contains(&m.window_id);
                if let Some(prev) = active.remove(&m.window_id) {
                    // Seamless mid-flight redirection from the window's exact live position.
                    let start = Rect::new(
                        prev.current.x,
                        prev.current.y,
                        m.to.width,
                        m.to.height,
                    );
                    if (prev.current.width - m.to.width).abs() > 1.0
                        || (prev.current.height - m.to.height).abs() > 1.0
                    {
                        apply_full_rect(hwnd, start, prev.insets);
                    }
                    next_active.insert(
                        m.window_id,
                        ActiveWindowAnim {
                            start,
                            current: start,
                            target: m.to,
                            insets: prev.insets,
                            hide_on_finish,
                        },
                    );
                } else {
                    let insets = dwm_border_insets_for_hwnd(hwnd);
                    let start = Rect::new(m.from.x, m.from.y, m.to.width, m.to.height);
                    if m.show_first {
                        // Position off-screen at the exact strip edge BEFORE showing so the window
                        // slides cleanly into view without popping.
                        apply_full_rect(hwnd, start, insets);
                        show_window(m.window_id);
                    } else if (m.from.width - m.to.width).abs() > 1.0
                        || (m.from.height - m.to.height).abs() > 1.0
                    {
                        apply_full_rect(hwnd, start, insets);
                    }
                    next_active.insert(
                        m.window_id,
                        ActiveWindowAnim {
                            start,
                            current: start,
                            target: m.to,
                            insets,
                            hide_on_finish,
                        },
                    );
                }
            }

            active = next_active;
            anim_start = Instant::now();
            anim_duration = Duration::from_millis(batch.duration_ms.clamp(30, 1000) as u64);
        }

        if active.is_empty() {
            continue;
        }

        let elapsed = anim_start.elapsed().as_secs_f64();
        let dur = anim_duration.as_secs_f64().max(0.01);
        let t = (elapsed / dur).clamp(0.0, 1.0);
        let e = niri_ease_out(t);

        let count = active.len() as i32;
        if let Ok(mut hdwp) = BeginDeferWindowPos(count) {
            let mut valid = true;
            for (&wid, anim) in active.iter_mut() {
                let hwnd = hwnd_from_id(wid);
                if !IsWindow(hwnd).as_bool() {
                    continue;
                }
                let cur_x = anim.start.x + (anim.target.x - anim.start.x) * e;
                let cur_y = anim.start.y + (anim.target.y - anim.start.y) * e;
                anim.current.x = cur_x;
                anim.current.y = cur_y;

                let (bl, bt, _, _) = anim.insets;
                let x = cur_x.round() as i32 - bl;
                let y = cur_y.round() as i32 - bt;

                match DeferWindowPos(
                    hdwp,
                    hwnd,
                    HWND(std::ptr::null_mut()),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                ) {
                    Ok(next) => hdwp = next,
                    Err(_) => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                let _ = EndDeferWindowPos(hdwp);
            }
        }

        if let Some(ref bs) = border_sync {
            bs.sync_now();
        }

        if t >= 1.0 {
            let to_hide: Vec<WindowId> = active
                .iter()
                .filter(|(_, a)| a.hide_on_finish)
                .map(|(wid, _)| *wid)
                .collect();
            active.clear();
            for wid in to_hide {
                hide_window(wid);
            }
            if let Some(ref bs) = border_sync {
                bs.sync_now();
            }
        } else {
            let _ = DwmFlush();
        }
    }
}

unsafe fn apply_full_rect(hwnd: HWND, rect: Rect, insets: (i32, i32, i32, i32)) {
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
