use crate::windows_api::{
    hwnd_from_id, id_from_hwnd, offscreen_park_x, try_get_live_visible_bounds,
};
use aerospace_core::config::FocusedBorderConfig;
use aerospace_core::model::{Rect, WindowId};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAKED,
    DWMWA_COLOR_DEFAULT, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromWindow, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO,
    BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetWindow,
    GetWindowLongW, IsIconic, IsWindow, IsWindowVisible, KillTimer, PostMessageW, RegisterClassW,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GWL_EXSTYLE,
    GWL_STYLE, GW_HWNDPREV, HWND_MESSAGE,
    HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, MSG, OBJID_WINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOREDRAW, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

const WM_SYNC_BORDERS: u32 = WM_APP + 101;
const WM_SHUTDOWN_BORDERS: u32 = WM_APP + 102;
const POLL_TIMER_ID: usize = 1;
const POLL_INTERVAL_MS: u32 = 60;
const DWMWCP_DONOTROUND: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimBorderMode {
    Idle,
    /// Preparing borders (painting updated focused/unfocused colors & creating off-screen borders
    /// for incoming columns) right before `ScrollAnimator` shows its topmost overlay.
    Preparing,
    /// Actively sliding: keep `anim_moving` borders visible but parked off-screen so their DWM
    /// thumbnails composite cleanly at 120Hz without leaking through viewport gaps; hide others.
    ParkedForAnim,
}

#[derive(Clone)]
struct BorderSnapshot {
    managed: Vec<WindowId>,
    hidden_or_parked: HashSet<WindowId>,
    focused: Option<WindowId>,
    wm_fullscreen: HashSet<WindowId>,
    config: FocusedBorderConfig,
    wm_enabled: bool,
    anim_mode: AnimBorderMode,
    anim_moving: HashSet<WindowId>,
    anim_border_hwnds: HashMap<WindowId, (isize, i32, i32)>,
    shutdown: bool,
    requested_gen: u64,
    applied_gen: u64,
}

impl Default for BorderSnapshot {
    fn default() -> Self {
        Self {
            managed: Vec::new(),
            hidden_or_parked: HashSet::new(),
            focused: None,
            wm_fullscreen: HashSet::new(),
            config: FocusedBorderConfig::default(),
            wm_enabled: true,
            anim_mode: AnimBorderMode::Idle,
            anim_moving: HashSet::new(),
            anim_border_hwnds: HashMap::new(),
            shutdown: false,
            requested_gen: 0,
            applied_gen: 0,
        }
    }
}

struct BorderShared {
    state: Mutex<BorderSnapshot>,
    cv: Condvar,
    wake_hwnd: AtomicIsize,
}

impl BorderShared {
    fn post_wake(&self, msg: u32) {
        let raw = self.wake_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut c_void), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn wait_for_gen(&self, target_gen: u64, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        if let Ok(mut g) = self.state.lock() {
            while g.applied_gen < target_gen && !g.shutdown {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match self.cv.wait_timeout(g, rem) {
                    Ok((guard, res)) => {
                        g = guard;
                        if res.timed_out() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct BorderSyncHandle {
    shared: Arc<BorderShared>,
}

impl BorderSyncHandle {
    /// Ensures borders for `moving_ids` exist and are painted with the latest focus colors before
    /// `ScrollAnimator` reveals its overlay, returning `(border_hwnd, w, h)` for thumbnail capture.
    pub fn prepare_animation_and_get_hwnds(
        &self,
        moving_ids: &[WindowId],
        timeout: Duration,
    ) -> HashMap<WindowId, (isize, i32, i32)> {
        let target_gen = {
            let Ok(mut g) = self.shared.state.lock() else {
                return HashMap::new();
            };
            if g.anim_mode == AnimBorderMode::Idle {
                g.anim_mode = AnimBorderMode::Preparing;
            }
            g.anim_moving.clear();
            g.anim_moving.extend(moving_ids.iter().copied());
            g.requested_gen += 1;
            g.requested_gen
        };
        self.shared.post_wake(WM_SYNC_BORDERS);
        self.shared.wait_for_gen(target_gen, timeout);
        self.shared
            .state
            .lock()
            .map(|g| g.anim_border_hwnds.clone())
            .unwrap_or_default()
    }

    /// Parks active borders off-screen (still `WS_VISIBLE`) right after `ScrollAnimator` covers
    /// the viewport so borders stay live in DWM thumbnails without leaking behind viewport gaps.
    pub fn park_borders_for_animation(&self) {
        if let Ok(mut g) = self.shared.state.lock() {
            if g.anim_mode == AnimBorderMode::ParkedForAnim {
                return;
            }
            g.anim_mode = AnimBorderMode::ParkedForAnim;
            g.requested_gen += 1;
        }
        self.shared.post_wake(WM_SYNC_BORDERS);
    }

    pub fn set_animating_off(&self) {
        if let Ok(mut g) = self.shared.state.lock() {
            if g.anim_mode == AnimBorderMode::Idle {
                return;
            }
            g.anim_mode = AnimBorderMode::Idle;
            g.anim_moving.clear();
            g.requested_gen += 1;
        }
        self.shared.post_wake(WM_SYNC_BORDERS);
    }

    pub fn finish_animation_and_wait(&self, timeout: Duration) {
        let target_gen = {
            let Ok(mut g) = self.shared.state.lock() else {
                return;
            };
            g.anim_mode = AnimBorderMode::Idle;
            g.anim_moving.clear();
            g.requested_gen += 1;
            g.requested_gen
        };
        self.shared.post_wake(WM_SYNC_BORDERS);
        self.shared.wait_for_gen(target_gen, timeout);
    }
}

pub struct BorderController {
    shared: Arc<BorderShared>,
    thread: Option<JoinHandle<()>>,
}

impl BorderController {
    pub fn start() -> Self {
        let shared = Arc::new(BorderShared {
            state: Mutex::new(BorderSnapshot::default()),
            cv: Condvar::new(),
            wake_hwnd: AtomicIsize::new(0),
        });
        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("aerospace-border".into())
            .spawn(move || border_thread_main(thread_shared))
            .ok();
        Self {
            shared,
            thread: handle,
        }
    }

    pub fn sync_handle(&self) -> BorderSyncHandle {
        BorderSyncHandle {
            shared: Arc::clone(&self.shared),
        }
    }

    pub fn sync(
        &mut self,
        managed_windows: &[WindowId],
        hidden_or_parked: &HashSet<WindowId>,
        focused: Option<WindowId>,
        wm_fullscreen: &HashSet<WindowId>,
        config: &FocusedBorderConfig,
        wm_enabled: bool,
    ) {
        if let Ok(mut g) = self.shared.state.lock() {
            g.managed.clear();
            g.managed.extend_from_slice(managed_windows);
            g.hidden_or_parked.clone_from(hidden_or_parked);
            g.focused = focused;
            g.wm_fullscreen.clone_from(wm_fullscreen);
            g.config = config.clone();
            g.wm_enabled = wm_enabled;
            g.requested_gen += 1;
        }
        self.shared.post_wake(WM_SYNC_BORDERS);
    }

    pub fn shutdown(&mut self) {
        if let Ok(mut g) = self.shared.state.lock() {
            g.shutdown = true;
            self.shared.cv.notify_all();
        }
        self.shared.post_wake(WM_SHUTDOWN_BORDERS);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for BorderController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn rgb_to_colorref(rgb: u32) -> u32 {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    (b << 16) | (g << 8) | r
}

unsafe fn set_native_border_color(hwnd: HWND, rgb: u32) {
    if !IsWindow(hwnd).as_bool() {
        return;
    }
    let colorref = rgb_to_colorref(rgb);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR,
        &colorref as *const u32 as *const c_void,
        size_of::<u32>() as u32,
    );
}

pub fn restore_window_border_color(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let default_color = DWMWA_COLOR_DEFAULT;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &default_color as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
    }
}

struct BorderSurface {
    hdc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
    painted_band: usize,
}

impl BorderSurface {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let Ok(hbmp) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(hbmp);
            let _ = DeleteDC(hdc);
            return None;
        }
        let old_obj = SelectObject(hdc, hbmp);
        Some(Self {
            hdc,
            hbmp,
            old_obj,
            bits: bits as *mut u32,
            width,
            height,
            painted_band: 0,
        })
    }

    unsafe fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        std::slice::from_raw_parts_mut(self.bits, len)
    }
}

impl Drop for BorderSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.hdc, self.old_obj);
            let _ = DeleteObject(self.hbmp);
            let _ = DeleteDC(self.hdc);
        }
    }
}

struct BorderOverlay {
    hwnd: HWND,
    visible: bool,
    is_topmost: bool,
    rect: (i32, i32, i32, i32),
    color: u32,
    stroke_px: u32,
    radius_px: u32,
    square_corners: Option<bool>,
    surface: Option<BorderSurface>,
}

impl BorderOverlay {
    unsafe fn create(class_name: windows::core::PCWSTR) -> Option<Self> {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class_name,
            w!("AeroSpaceWindowBorder"),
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
            return None;
        };

        let enable = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &enable as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_EXCLUDED_FROM_PEEK,
            &enable as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        );

        Some(Self {
            hwnd,
            visible: false,
            is_topmost: false,
            rect: (0, 0, 0, 0),
            color: 0,
            stroke_px: 0,
            radius_px: 0,
            square_corners: None,
            surface: None,
        })
    }

    unsafe fn hide(&mut self) {
        if self.visible || IsWindowVisible(self.hwnd).as_bool() {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            self.visible = false;
        }
    }

    unsafe fn destroy(mut self) {
        self.surface.take();
        if IsWindow(self.hwnd).as_bool() {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn border_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

struct BorderThreadState {
    shared: Arc<BorderShared>,
    class_name: windows::core::PCWSTR,
    wake_hwnd: HWND,
    overlays: HashMap<WindowId, BorderOverlay>,
    movesize_active: HashSet<WindowId>,
    snapshot: BorderSnapshot,
    timer_active: bool,
}

impl BorderThreadState {
    unsafe fn sync_now(&mut self) -> bool {
        let snapshot = {
            let Ok(g) = self.shared.state.lock() else {
                return false;
            };
            if g.shutdown {
                return true;
            }
            g.clone()
        };

        let (any_visible, anim_hwnds) = sync_overlays(
            self.class_name,
            &mut self.overlays,
            &mut self.movesize_active,
            &snapshot,
        );

        let want_timer = any_visible && snapshot.anim_mode == AnimBorderMode::Idle;
        if want_timer && !self.timer_active {
            SetTimer(self.wake_hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, None);
            self.timer_active = true;
        } else if !want_timer && self.timer_active {
            let _ = KillTimer(self.wake_hwnd, POLL_TIMER_ID);
            self.timer_active = false;
        }

        if let Ok(mut g) = self.shared.state.lock() {
            if snapshot.anim_mode != AnimBorderMode::Idle {
                g.anim_border_hwnds = anim_hwnds;
            }
            if g.applied_gen < snapshot.requested_gen {
                g.applied_gen = snapshot.requested_gen;
                self.shared.cv.notify_all();
            }
        }
        self.snapshot = snapshot;
        false
    }
}

thread_local! {
    static BORDER_THREAD_STATE: RefCell<Option<BorderThreadState>> = const { RefCell::new(None) };
}

unsafe extern "system" fn border_location_change_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.0.is_null() || id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    let wid = id_from_hwnd(hwnd);

    BORDER_THREAD_STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = guard.as_mut() else {
            return;
        };

        let has_pending_sync = state
            .shared
            .state
            .lock()
            .map(|g| g.requested_gen > g.applied_gen)
            .unwrap_or(false);

        if has_pending_sync {
            let _ = state.sync_now();
            return;
        }

        if !state.snapshot.wm_enabled
            || !state.snapshot.config.enabled
            || state.snapshot.anim_mode != AnimBorderMode::Idle
        {
            return;
        }
        if state.snapshot.hidden_or_parked.contains(&wid)
            || state.movesize_active.contains(&wid)
            || !state.snapshot.managed.contains(&wid)
        {
            return;
        }

        let park_x = offscreen_park_x();
        let res = sync_single_overlay(
            state.class_name,
            &mut state.overlays,
            &state.movesize_active,
            &state.snapshot,
            wid,
            park_x,
            false,
            true,
        );
        if res.visible && !state.timer_active {
            SetTimer(state.wake_hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, None);
            state.timer_active = true;
        }
    });
}

unsafe extern "system" fn border_movesize_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.0.is_null() || id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    let wid = id_from_hwnd(hwnd);

    BORDER_THREAD_STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = guard.as_mut() else {
            return;
        };

        if event == EVENT_SYSTEM_MOVESIZESTART {
            if !state.snapshot.wm_enabled
                || !state.snapshot.config.enabled
                || state.snapshot.anim_mode != AnimBorderMode::Idle
                || !state.snapshot.managed.contains(&wid)
                || state.snapshot.hidden_or_parked.contains(&wid)
            {
                return;
            }
            state.movesize_active.insert(wid);
            if let Some(ov) = state.overlays.get_mut(&wid) {
                ov.hide();
            }
            let color = if Some(wid) == state.snapshot.focused {
                state.snapshot.config.color
            } else {
                state.snapshot.config.unfocused_color
            };
            set_native_border_color(hwnd, color);
        } else if event == EVENT_SYSTEM_MOVESIZEEND {
            let was_active = state.movesize_active.remove(&wid);
            if was_active {
                restore_window_border_color(wid);
            }
            if state.snapshot.wm_enabled
                && state.snapshot.config.enabled
                && state.snapshot.anim_mode == AnimBorderMode::Idle
                && state.snapshot.managed.contains(&wid)
                && !state.snapshot.hidden_or_parked.contains(&wid)
            {
                let park_x = offscreen_park_x();
                let res = sync_single_overlay(
                    state.class_name,
                    &mut state.overlays,
                    &state.movesize_active,
                    &state.snapshot,
                    wid,
                    park_x,
                    true,
                    true,
                );
                if res.visible && !state.timer_active {
                    SetTimer(state.wake_hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, None);
                    state.timer_active = true;
                }
            }
        }
    });
}

fn border_thread_main(shared: Arc<BorderShared>) {
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("AeroSpaceWindowBorderClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(border_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(wake_hwnd) = CreateWindowExW(
            Default::default(),
            class_name,
            w!("AeroSpaceBorderWake"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        ) else {
            tracing::error!("Failed to create border wake window");
            return;
        };

        shared
            .wake_hwnd
            .store(wake_hwnd.0 as isize, Ordering::Release);

        BORDER_THREAD_STATE.with(|cell| {
            *cell.borrow_mut() = Some(BorderThreadState {
                shared: Arc::clone(&shared),
                class_name,
                wake_hwnd,
                overlays: HashMap::new(),
                movesize_active: HashSet::new(),
                snapshot: BorderSnapshot::default(),
                timer_active: false,
            });
        });

        let location_hook = SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(border_location_change_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let movesize_hook = SetWinEventHook(
            EVENT_SYSTEM_MOVESIZESTART,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(border_movesize_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );

        let _ = BORDER_THREAD_STATE.with(|cell| {
            cell.try_borrow_mut()
                .ok()
                .and_then(|mut g| g.as_mut().map(|s| s.sync_now()))
                .unwrap_or(false)
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_SHUTDOWN_BORDERS => break,
                WM_SYNC_BORDERS | WM_TIMER => {
                    let should_exit = BORDER_THREAD_STATE.with(|cell| {
                        cell.try_borrow_mut()
                            .ok()
                            .and_then(|mut g| g.as_mut().map(|s| s.sync_now()))
                            .unwrap_or(false)
                    });
                    if should_exit {
                        break;
                    }
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        if !movesize_hook.is_invalid() {
            let _ = UnhookWinEvent(movesize_hook);
        }
        if !location_hook.is_invalid() {
            let _ = UnhookWinEvent(location_hook);
        }

        let state = BORDER_THREAD_STATE.with(|cell| cell.borrow_mut().take());
        shared.wake_hwnd.store(0, Ordering::Release);
        if let Some(mut state) = state {
            for wid in state.movesize_active.drain() {
                restore_window_border_color(wid);
            }
            if state.timer_active {
                let _ = KillTimer(state.wake_hwnd, POLL_TIMER_ID);
            }
            for (_, overlay) in state.overlays.drain() {
                overlay.destroy();
            }
            let _ = DestroyWindow(state.wake_hwnd);
        } else {
            let _ = DestroyWindow(wake_hwnd);
        }
    }
}

struct SingleOverlayResult {
    visible: bool,
    anim_hwnd: Option<(isize, i32, i32)>,
}

#[allow(clippy::too_many_arguments)]
unsafe fn sync_single_overlay(
    class_name: windows::core::PCWSTR,
    overlays: &mut HashMap<WindowId, BorderOverlay>,
    movesize_active: &HashSet<WindowId>,
    snapshot: &BorderSnapshot,
    wid: WindowId,
    park_x: i32,
    refresh_insets: bool,
    hide_if_offscreen_parked: bool,
) -> SingleOverlayResult {
    let hidden = SingleOverlayResult {
        visible: false,
        anim_hwnd: None,
    };

    let in_anim = snapshot.anim_mode != AnimBorderMode::Idle;
    let is_anim_moving = in_anim && snapshot.anim_moving.contains(&wid);

    if in_anim && !is_anim_moving {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    }

    if !is_anim_moving && (snapshot.hidden_or_parked.contains(&wid) || movesize_active.contains(&wid))
    {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    }

    let target = hwnd_from_id(wid);
    if !IsWindow(target).as_bool()
        || !IsWindowVisible(target).as_bool()
        || IsIconic(target).as_bool()
        || (refresh_insets && is_dwm_cloaked(target))
    {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    }

    let Some(ext) = try_get_live_visible_bounds(target, refresh_insets) else {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    };

    let raw_x = ext.x.round() as i32;
    let y = ext.y.round() as i32;
    let w = ext.width.round() as i32;
    let h = ext.height.round() as i32;
    if w < 4 || h < 4 || (hide_if_offscreen_parked && raw_x >= park_x - 300) {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    }

    let is_fs = !snapshot.config.show_in_fullscreen
        && (snapshot.wm_fullscreen.contains(&wid) || is_hwnd_native_fullscreen(target, ext));
    if is_fs {
        if let Some(ov) = overlays.get_mut(&wid) {
            ov.hide();
        }
        return hidden;
    }

    // During `ParkedForAnim`, park moving borders off-screen (still WS_VISIBLE) so their DWM
    // thumbnails stay live at 120Hz without leaking behind ScrollAnimator's transparent gaps.
    let x = if snapshot.anim_mode == AnimBorderMode::ParkedForAnim {
        park_x
    } else {
        raw_x
    };

    let color = if Some(wid) == snapshot.focused {
        snapshot.config.color
    } else {
        snapshot.config.unfocused_color
    };

    let dpi = GetDpiForWindow(target);
    let scale = if dpi > 0 {
        (dpi as f64 / 96.0).max(1.0)
    } else {
        1.0
    };
    let stroke_px = ((snapshot.config.width as f64) * scale)
        .round()
        .max(1.0) as u32;
    let ov = match overlays.entry(wid) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            let Some(created) = BorderOverlay::create(class_name) else {
                return hidden;
            };
            e.insert(created)
        }
    };

    let square_corners = if refresh_insets || ov.square_corners.is_none() {
        let sq = window_prefers_square_corners(target);
        ov.square_corners = Some(sq);
        sq
    } else {
        ov.square_corners.unwrap_or(false)
    };
    let radius_px = if square_corners {
        0
    } else {
        ((snapshot.config.radius as f64) * scale).round().max(0.0) as u32
    };

    let size_changed = ov.rect.2 != w || ov.rect.3 != h || ov.surface.is_none();
    let pos_changed = ov.rect.0 != x || ov.rect.1 != y;
    let style_changed =
        ov.color != color || ov.stroke_px != stroke_px || ov.radius_px != radius_px;

    let mut updated_pos_via_ulw = false;
    if size_changed || style_changed {
        if size_changed {
            ov.surface = BorderSurface::new(w, h);
        }
        let Some(ref mut surf) = ov.surface else {
            return hidden;
        };
        let prev_band = surf.painted_band;
        let new_band = render_rounded_border_band(
            surf.pixels_mut(),
            w as usize,
            h as usize,
            color,
            stroke_px,
            radius_px,
            prev_band,
        );
        surf.painted_band = new_band;

        let pt_dst = POINT { x, y };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE { cx: w, cy: h };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            ov.hwnd,
            None,
            Some(&pt_dst),
            Some(&size),
            surf.hdc,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        ov.rect = (x, y, w, h);
        ov.color = color;
        ov.stroke_px = stroke_px;
        ov.radius_px = radius_px;
        updated_pos_via_ulw = true;
    }

    let actually_visible = IsWindowVisible(ov.hwnd).as_bool();
    if snapshot.anim_mode == AnimBorderMode::ParkedForAnim {
        if pos_changed && !updated_pos_via_ulw {
            let _ = SetWindowPos(
                ov.hwnd,
                HWND(null_mut()),
                x,
                y,
                w,
                h,
                SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_NOSENDCHANGING
                    | SWP_NOREDRAW,
            );
            ov.rect = (x, y, w, h);
        }
        if !actually_visible {
            let _ = ShowWindow(ov.hwnd, SW_SHOWNOACTIVATE);
        }
        ov.visible = true;
        return SingleOverlayResult {
            visible: true,
            anim_hwnd: Some((ov.hwnd.0 as isize, w, h)),
        };
    }

    let target_topmost = (GetWindowLongW(target, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
    let prev = GetWindow(target, GW_HWNDPREV).unwrap_or(HWND(null_mut()));
    let z_ok = prev == ov.hwnd && ov.is_topmost == target_topmost;

    if !actually_visible || !ov.visible || !z_ok || (pos_changed && !updated_pos_via_ulw) {
        if ov.is_topmost != target_topmost {
            let band_hwnd = if target_topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                ov.hwnd,
                band_hwnd,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOREDRAW,
            );
            ov.is_topmost = target_topmost;
        }

        let mut flags = SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_SHOWWINDOW | SWP_NOREDRAW;
        if updated_pos_via_ulw || !pos_changed {
            flags |= SWP_NOMOVE | SWP_NOSIZE;
        } else {
            flags |= SWP_NOSIZE;
        }

        let insert_after = if prev == ov.hwnd {
            flags |= SWP_NOZORDER;
            HWND(null_mut())
        } else if prev.0.is_null() {
            if target_topmost {
                HWND_TOPMOST
            } else {
                HWND_TOP
            }
        } else if !target_topmost
            && (GetWindowLongW(prev, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0
        {
            HWND_TOP
        } else {
            prev
        };

        let _ = SetWindowPos(ov.hwnd, insert_after, x, y, w, h, flags);
        if !IsWindowVisible(ov.hwnd).as_bool() {
            let _ = ShowWindow(ov.hwnd, SW_SHOWNOACTIVATE);
        }
        ov.rect = (x, y, w, h);
        ov.visible = true;
    }

    SingleOverlayResult {
        visible: true,
        anim_hwnd: is_anim_moving.then_some((ov.hwnd.0 as isize, w, h)),
    }
}

unsafe fn sync_overlays(
    class_name: windows::core::PCWSTR,
    overlays: &mut HashMap<WindowId, BorderOverlay>,
    movesize_active: &mut HashSet<WindowId>,
    snapshot: &BorderSnapshot,
) -> (bool, HashMap<WindowId, (isize, i32, i32)>) {
    let mut anim_hwnds: HashMap<WindowId, (isize, i32, i32)> = HashMap::new();
    let active_set: HashSet<WindowId> = snapshot.managed.iter().copied().collect();
    let stale_movesize: Vec<WindowId> = movesize_active
        .iter()
        .copied()
        .filter(|wid| !active_set.contains(wid) || !IsWindow(hwnd_from_id(*wid)).as_bool())
        .collect();
    for wid in stale_movesize {
        movesize_active.remove(&wid);
        restore_window_border_color(wid);
    }
    let stale: Vec<WindowId> = overlays
        .keys()
        .copied()
        .filter(|wid| !active_set.contains(wid) || !IsWindow(hwnd_from_id(*wid)).as_bool())
        .collect();
    for wid in stale {
        if let Some(ov) = overlays.remove(&wid) {
            ov.destroy();
        }
    }

    if !snapshot.wm_enabled || !snapshot.config.enabled {
        for wid in movesize_active.drain() {
            restore_window_border_color(wid);
        }
        for ov in overlays.values_mut() {
            ov.hide();
        }
        return (false, anim_hwnds);
    }

    let park_x = offscreen_park_x();
    let mut any_visible = false;

    for &wid in &snapshot.managed {
        let res = sync_single_overlay(
            class_name,
            overlays,
            movesize_active,
            snapshot,
            wid,
            park_x,
            true,
            false,
        );
        if let Some(anim) = res.anim_hwnd {
            anim_hwnds.insert(wid, anim);
        }
        any_visible |= res.visible;
    }

    (any_visible, anim_hwnds)
}

/// Renders an anti-aliased inset rounded-rectangle ring into a premultiplied BGRA pixel buffer.
///
/// Only touches the outer perimeter band (`max(prev_band, new_band)`), leaving the transparent
/// interior untouched so focus-switch color repaints complete in sub-millisecond time.
pub fn render_rounded_border_band(
    buf: &mut [u32],
    width: usize,
    height: usize,
    color_rgb: u32,
    stroke: u32,
    radius: u32,
    prev_band: usize,
) -> usize {
    if width == 0 || height == 0 || buf.len() < width * height {
        return 0;
    }
    let wf = width as f64;
    let hf = height as f64;
    let half_w = wf * 0.5;
    let half_h = hf * 0.5;
    let s = (stroke as f64).clamp(1.0, half_w.min(half_h));
    let r_out = (radius as f64).clamp(0.0, half_w.min(half_h));
    let r_in = (r_out - s).max(0.0);
    let inner_hw = (half_w - s).max(0.0);
    let inner_hh = (half_h - s).max(0.0);

    let r = ((color_rgb >> 16) & 0xFF) as f64;
    let g = ((color_rgb >> 8) & 0xFF) as f64;
    let b = (color_rgb & 0xFF) as f64;

    let new_band = ((r_out.ceil().max(s.ceil()) as usize) + 2).min(width.min(height) / 2 + 1);
    let band = new_band.max(prev_band).min(width.min(height) / 2 + 1);

    let paint_pixel = |px: usize, py: usize| -> u32 {
        let cx = (px as f64 + 0.5) - half_w;
        let cy = (py as f64 + 0.5) - half_h;
        let d_out = rounded_rect_sdf(cx, cy, half_w, half_h, r_out);
        let d_in = rounded_rect_sdf(cx, cy, inner_hw, inner_hh, r_in);
        let a_out = (0.5 - d_out).clamp(0.0, 1.0);
        let a_in = (d_in + 0.5).clamp(0.0, 1.0);
        let alpha = a_out * a_in;
        if alpha <= 0.001 {
            return 0;
        }
        let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
        let pr = ((r * alpha).round().clamp(0.0, 255.0)) as u32;
        let pg = ((g * alpha).round().clamp(0.0, 255.0)) as u32;
        let pb = ((b * alpha).round().clamp(0.0, 255.0)) as u32;
        (a << 24) | (pr << 16) | (pg << 8) | pb
    };

    let top_end = band.min(height);
    for py in 0..top_end {
        let row = py * width;
        for px in 0..width {
            buf[row + px] = paint_pixel(px, py);
        }
    }

    let bot_start = height.saturating_sub(band).max(top_end);
    for py in bot_start..height {
        let row = py * width;
        for px in 0..width {
            buf[row + px] = paint_pixel(px, py);
        }
    }

    let left_end = band.min(width);
    let right_start = width.saturating_sub(band).max(left_end);
    for py in top_end..bot_start {
        let row = py * width;
        for px in 0..left_end {
            buf[row + px] = paint_pixel(px, py);
        }
        for px in right_start..width {
            buf[row + px] = paint_pixel(px, py);
        }
    }

    new_band
}

#[inline]
fn rounded_rect_sdf(cx: f64, cy: f64, half_w: f64, half_h: f64, r: f64) -> f64 {
    let qx = cx.abs() - (half_w - r);
    let qy = cy.abs() - (half_h - r);
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    (out_x * out_x + out_y * out_y).sqrt() + qx.max(qy).min(0.0) - r
}

unsafe fn is_dwm_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let res = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        size_of::<u32>() as u32,
    );
    res.is_ok() && cloaked != 0
}

unsafe fn window_prefers_square_corners(hwnd: HWND) -> bool {
    let mut pref: u32 = 0;
    let res = DwmGetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &mut pref as *mut u32 as *mut c_void,
        size_of::<u32>() as u32,
    );
    res.is_ok() && pref == DWMWCP_DONOTROUND
}

unsafe fn is_hwnd_native_fullscreen(hwnd: HWND, win_rect: Rect) -> bool {
    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if hmon.is_invalid() {
        return false;
    }
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
        return false;
    }
    let mon_rect = Rect::new(
        mi.rcMonitor.left as f64,
        mi.rcMonitor.top as f64,
        (mi.rcMonitor.right - mi.rcMonitor.left) as f64,
        (mi.rcMonitor.bottom - mi.rcMonitor.top) as f64,
    );
    let work_rect = Rect::new(
        mi.rcWork.left as f64,
        mi.rcWork.top as f64,
        (mi.rcWork.right - mi.rcWork.left) as f64,
        (mi.rcWork.bottom - mi.rcWork.top) as f64,
    );
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let has_thickframe = (style & WS_THICKFRAME.0) != 0;
    is_rect_native_fullscreen(win_rect, mon_rect, work_rect, has_thickframe)
}

pub fn is_rect_native_fullscreen(
    win: Rect,
    mon: Rect,
    work: Rect,
    has_thickframe: bool,
) -> bool {
    const TOL: f64 = 2.0;
    let covers_monitor = win.min_x() <= mon.min_x() + TOL
        && win.min_y() <= mon.min_y() + TOL
        && win.max_x() >= mon.max_x() - TOL
        && win.max_y() >= mon.max_y() - TOL;
    if !covers_monitor {
        return false;
    }
    let taskbar_visible = (mon.min_x() - work.min_x()).abs() > TOL
        || (mon.min_y() - work.min_y()).abs() > TOL
        || (mon.max_x() - work.max_x()).abs() > TOL
        || (mon.max_y() - work.max_y()).abs() > TOL;
    taskbar_visible || !has_thickframe
}
