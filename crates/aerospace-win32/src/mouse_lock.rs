use aerospace_core::model::Rect;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetCursorPos,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HC_ACTION, LLMHF_INJECTED,
    MSLLHOOKSTRUCT, MSG, WH_MOUSE_LL, WM_MOUSEMOVE, WM_QUIT,
};

static LOCK_ENABLED: AtomicBool = AtomicBool::new(false);
static LOCK_LEFT: AtomicI32 = AtomicI32::new(0);
static LOCK_TOP: AtomicI32 = AtomicI32::new(0);
static LOCK_RIGHT: AtomicI32 = AtomicI32::new(0);
static LOCK_BOTTOM: AtomicI32 = AtomicI32::new(0);

/// Pure boundary check for the low-level mouse barrier.
/// Returns `Some((cx, cy))` if `(x, y)` lies outside `[left, right) x [top, bottom)`,
/// or `None` if it is already inside or the bounds are degenerate.
pub fn clamp_point_to_bounds(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> Option<(i32, i32)> {
    if left >= right || top >= bottom {
        return None;
    }
    if x >= left && x < right && y >= top && y < bottom {
        return None;
    }
    Some((x.clamp(left, right - 1), y.clamp(top, bottom - 1)))
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32
        && wparam.0 as u32 == WM_MOUSEMOVE
        && LOCK_ENABLED.load(Ordering::Relaxed)
    {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if (info.flags & LLMHF_INJECTED) == 0 {
            let left = LOCK_LEFT.load(Ordering::Relaxed);
            let top = LOCK_TOP.load(Ordering::Relaxed);
            let right = LOCK_RIGHT.load(Ordering::Relaxed);
            let bottom = LOCK_BOTTOM.load(Ordering::Relaxed);
            if let Some((cx, cy)) =
                clamp_point_to_bounds(info.pt.x, info.pt.y, left, top, right, bottom)
            {
                let _ = SetCursorPos(cx, cy);
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

pub struct MouseLockController {
    hook_tid: AtomicU32,
    handle: Option<thread::JoinHandle<()>>,
}

impl Default for MouseLockController {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseLockController {
    pub fn new() -> Self {
        Self {
            hook_tid: AtomicU32::new(0),
            handle: None,
        }
    }

    pub fn sync(&mut self, enabled: bool, monitor_rect: Option<Rect>) {
        if let Some(rect) = monitor_rect {
            let left = rect.x.round() as i32;
            let top = rect.y.round() as i32;
            let right = (rect.x + rect.width).round() as i32;
            let bottom = (rect.y + rect.height).round() as i32;
            LOCK_LEFT.store(left, Ordering::Relaxed);
            LOCK_TOP.store(top, Ordering::Relaxed);
            LOCK_RIGHT.store(right, Ordering::Relaxed);
            LOCK_BOTTOM.store(bottom, Ordering::Relaxed);
            LOCK_ENABLED.store(enabled && left < right && top < bottom, Ordering::Relaxed);
        } else {
            LOCK_ENABLED.store(false, Ordering::Relaxed);
        }

        if enabled && monitor_rect.is_some() {
            if self.handle.is_none() {
                let (tid_tx, tid_rx) = mpsc::channel();
                let handle = thread::spawn(move || unsafe {
                    let tid = GetCurrentThreadId();
                    let _ = tid_tx.send(tid);
                    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0);
                    let Ok(hook) = hook else {
                        tracing::error!("Failed to install WH_MOUSE_LL hook");
                        return;
                    };
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let _ = UnhookWindowsHookEx(hook);
                });
                if let Ok(tid) = tid_rx.recv() {
                    self.hook_tid.store(tid, Ordering::Relaxed);
                }
                self.handle = Some(handle);
            }
        } else {
            self.shutdown();
        }
    }

    pub fn shutdown(&mut self) {
        LOCK_ENABLED.store(false, Ordering::Relaxed);
        let tid = self.hook_tid.swap(0, Ordering::Relaxed);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MouseLockController {
    fn drop(&mut self) {
        self.shutdown();
    }
}
