use aerospace_core::model::{Point, Rect, WindowId};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{
    BOOL, COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BeginDeferWindowPos, BringWindowToTop, CreateWindowExW,
    DeferWindowPos, DefWindowProcW, DispatchMessageW, EndDeferWindowPos, EnumWindows,
    FlashWindowEx, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    PostMessageW, RegisterClassW, SetCursorPos, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage, ASFW_ANY, FLASHWINFO, FLASHW_STOP,
    GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HWND_BOTTOM, HWND_TOP, LWA_ALPHA, MSG,
    SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, WM_CLOSE, WNDCLASSW,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_POPUP,
    WS_THICKFRAME, WS_VISIBLE,
};

#[derive(Debug, Clone)]
pub struct OsWindowInfo {
    pub id: WindowId,
    pub title: String,
    pub class_name: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub app_pid: i32,
    pub app_exec_path: String,
    pub rect: Rect,
    pub is_minimized: bool,
    pub is_floating_heuristic: bool,
}

const IGNORED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "Windows.UI.Core.CoreWindow",
    "ForegroundStaging",
    "ApplicationManager_DesktopShellWindow",
    "EdgeUiInputTopWndClass",
    "NarratorHelperWindow",
    "AeroSpaceWinTrayWindow",
    "AeroSpaceWinBorderWindow",
    "AeroSpaceWinCursorTrailWindow",
    "AeroSpaceWinScrollOverlay",
];

/// Legacy Win32 / MMC classes whose custom frames or child layouts do not tile reliably.
const LEGACY_FLOATING_CLASSES: &[&str] = &[
    "MMCMainFrame",
    "#32770",
    "TaskManagerWindow",
    "RegEdit_RegEdit",
];

pub fn hwnd_from_id(id: WindowId) -> HWND {
    HWND(id.0 as usize as *mut c_void)
}

pub fn id_from_hwnd(hwnd: HWND) -> WindowId {
    WindowId(hwnd.0 as usize as u64)
}

pub fn enumerate_windows(tracked_hidden: &HashSet<WindowId>) -> Vec<OsWindowInfo> {
    struct Ctx<'a> {
        tracked_hidden: &'a HashSet<WindowId>,
        out: Vec<OsWindowInfo>,
    }

    let mut ctx = Ctx {
        tracked_hidden,
        out: Vec::new(),
    };

    unsafe {
        let ptr = &mut ctx as *mut Ctx<'_>;
        let _ = EnumWindows(Some(enum_windows_proc), LPARAM(ptr as isize));
    }

    return ctx.out;

    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx<'_>);
        if let Some(info) = inspect_window(hwnd, ctx.tracked_hidden) {
            ctx.out.push(info);
        }
        BOOL(1)
    }
}

pub fn inspect_window(hwnd: HWND, tracked_hidden: &HashSet<WindowId>) -> Option<OsWindowInfo> {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
            return None;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return None;
        }
        let wid = id_from_hwnd(hwnd);
        let is_tracked_hidden = tracked_hidden.contains(&wid);
        if !is_tracked_hidden && !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        if !is_tracked_hidden && is_dwm_cloaked(hwnd) {
            return None;
        }

        let class_name = get_class_name(hwnd);
        if class_name.is_empty() || IGNORED_CLASSES.contains(&class_name.as_str()) {
            return None;
        }

        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0 {
            return None;
        }

        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or(HWND(std::ptr::null_mut()));
        let has_owner = !owner.0.is_null();
        let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
        if has_owner && !is_app_window {
            // Skip tiny helper popups; allow titled owned dialogs as floating only if sizeable.
            return None;
        }

        let title = get_window_title(hwnd);
        let is_minimized = IsIconic(hwnd).as_bool();
        let raw_rect = get_raw_window_rect(hwnd);
        let ext_rect = try_get_dwm_extended_frame_bounds(hwnd);
        let rect = ext_rect.or(raw_rect).unwrap_or_default();
        if !is_minimized && (rect.width < 10.0 || rect.height < 10.0) {
            return None;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }

        let exec_path = query_process_path(pid).unwrap_or_default();
        let exe_stem = std::path::Path::new(&exec_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let app_bundle_id = exe_stem.to_lowercase();
        let app_name = exe_stem;

        let resizable = (style & WS_THICKFRAME.0) != 0 || (style & WS_MAXIMIZEBOX.0) != 0;
        let uipi_blocked = is_uipi_blocked_process(pid);
        let bounds_valid = is_minimized || are_bounds_capturable(raw_rect, ext_rect);
        let is_floating_heuristic = should_float_window(
            &class_name,
            resizable,
            bounds_valid,
            uipi_blocked,
        );

        Some(OsWindowInfo {
            id: wid,
            title,
            class_name,
            app_bundle_id,
            app_name,
            app_pid: pid as i32,
            app_exec_path: exec_path,
            rect,
            is_minimized,
            is_floating_heuristic,
        })
    }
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

unsafe fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = GetClassNameW(hwnd, &mut buf);
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

pub fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

unsafe fn query_process_path(pid: u32) -> Option<String> {
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
    let _ = CloseHandle(handle);
    if ok.is_ok() && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

pub fn try_get_dwm_extended_frame_bounds(hwnd: HWND) -> Option<Rect> {
    unsafe {
        let mut ext = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let r = rect_from_win32(ext);
            if r.width >= 1.0 && r.height >= 1.0 {
                return Some(r);
            }
        }
        None
    }
}

fn get_raw_window_rect(hwnd: HWND) -> Option<Rect> {
    unsafe {
        let mut raw = RECT::default();
        if GetWindowRect(hwnd, &mut raw).is_ok() {
            Some(rect_from_win32(raw))
        } else {
            None
        }
    }
}

pub fn get_visible_window_rect(hwnd: HWND) -> Rect {
    try_get_dwm_extended_frame_bounds(hwnd)
        .or_else(|| get_raw_window_rect(hwnd))
        .unwrap_or_default()
}

/// Validates that both raw and DWM extended frame bounds were captured and have plausible border insets.
pub fn are_bounds_capturable(raw: Option<Rect>, ext: Option<Rect>) -> bool {
    let (Some(r), Some(e)) = (raw, ext) else {
        return false;
    };
    if r.width < 10.0 || r.height < 10.0 || e.width < 10.0 || e.height < 10.0 {
        return false;
    }
    let dl = e.min_x() - r.min_x();
    let dt = e.min_y() - r.min_y();
    let dr = r.max_x() - e.max_x();
    let db = r.max_y() - e.max_y();
    let inset_ok = |d: f64| (-4.0..=48.0).contains(&d);
    inset_ok(dl) && inset_ok(dt) && inset_ok(dr) && inset_ok(db)
}

/// Pure decision function for floating heuristic: non-resizable windows, legacy MMC/dialog classes,
/// windows whose DWM bounds cannot be cleanly captured, or UIPI-blocked elevated processes default to floating.
pub fn should_float_window(
    class_name: &str,
    resizable: bool,
    bounds_capturable: bool,
    uipi_blocked: bool,
) -> bool {
    !resizable
        || !bounds_capturable
        || uipi_blocked
        || LEGACY_FLOATING_CLASSES.contains(&class_name)
}

fn current_process_is_elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(|| unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    })
}

/// Returns `true` when the target process runs elevated above our medium-integrity process
/// (so Windows UIPI blocks `SetWindowPos` / `ShowWindow`, as with Hyper-V Manager `mmc.exe`).
unsafe fn is_uipi_blocked_process(pid: u32) -> bool {
    if current_process_is_elevated() {
        return false;
    }
    let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return true;
    };
    let mut token = HANDLE::default();
    let blocked = if OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token).is_err() {
        // Medium-integrity processes receive ERROR_ACCESS_DENIED opening an elevated process token.
        true
    } else {
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        !ok || elev.TokenIsElevated != 0
    };
    let _ = CloseHandle(proc_handle);
    blocked
}

type DwmInsets = (i32, i32, i32, i32);
type InsetsCache = HashMap<(isize, u32, bool), DwmInsets>;

static DWM_INSETS_CACHE: OnceLock<Mutex<InsetsCache>> = OnceLock::new();

fn insets_cache() -> &'static Mutex<InsetsCache> {
    DWM_INSETS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Applies cached DWM shadow border insets `(left, top, right, bottom)` to a live `GetWindowRect`
/// `RECT` to obtain the visible extended frame rect without waiting on DWM compositor lag.
pub fn apply_dwm_insets(raw: RECT, insets: (i32, i32, i32, i32)) -> Option<Rect> {
    let (bl, bt, br, bb) = insets;
    let left = raw.left as f64 + bl as f64;
    let top = raw.top as f64 + bt as f64;
    let right = raw.right as f64 - br as f64;
    let bottom = raw.bottom as f64 - bb as f64;
    let width = right - left;
    let height = bottom - top;
    if width >= 1.0 && height >= 1.0 {
        Some(Rect::new(left, top, width, height))
    } else {
        None
    }
}

/// Validates that `raw` (`GetWindowRect`) and `ext` (`DWMWA_EXTENDED_FRAME_BOUNDS`) belong to the
/// same compositor frame. When a window was just moved asynchronously, `raw` updates immediately
/// while `ext` lags by 1 to 2 DWM frames, yielding negative, out-of-range, or asymmetric deltas.
pub fn validate_dwm_insets(raw: RECT, ext: RECT) -> Option<(i32, i32, i32, i32)> {
    let left = ext.left - raw.left;
    let top = ext.top - raw.top;
    let right = raw.right - ext.right;
    let bottom = raw.bottom - ext.bottom;
    let in_range = |v: i32| (0..=32).contains(&v);
    if !in_range(left) || !in_range(top) || !in_range(right) || !in_range(bottom) {
        return None;
    }
    if (left - right).abs() > 2 {
        return None;
    }
    Some((left, top, right, bottom))
}

/// Returns the live visible bounds of `hwnd` by combining `GetWindowRect` with cached DWM shadow
/// insets keyed by `(HWND, DPI, is_zoomed)`. When `refresh_insets` is false and the cache hits,
/// `DwmGetWindowAttribute` is skipped so mid-move updates never lag behind the DWM compositor.
pub(crate) unsafe fn try_get_live_visible_bounds(
    hwnd: HWND,
    refresh_insets: bool,
) -> Option<Rect> {
    let mut raw = RECT::default();
    if GetWindowRect(hwnd, &mut raw).is_err() {
        return try_get_dwm_extended_frame_bounds(hwnd);
    }

    let key = (
        hwnd.0 as isize,
        GetDpiForWindow(hwnd),
        IsZoomed(hwnd).as_bool(),
    );
    let cached = insets_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key).copied());

    if !refresh_insets {
        if let Some(insets) = cached {
            return apply_dwm_insets(raw, insets);
        }
    }

    let mut ext = RECT::default();
    let got_ext = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut ext as *mut RECT as *mut c_void,
        size_of::<RECT>() as u32,
    )
    .is_ok();

    if got_ext {
        if let Some(insets) = validate_dwm_insets(raw, ext) {
            if let Ok(mut cache) = insets_cache().lock() {
                if cache.len() > 256 {
                    cache.clear();
                }
                cache.insert(key, insets);
            }
            return apply_dwm_insets(raw, insets);
        }
    }

    if let Some(insets) = cached {
        return apply_dwm_insets(raw, insets);
    }

    if got_ext {
        let r = rect_from_win32(ext);
        if r.width >= 1.0 && r.height >= 1.0 {
            return Some(r);
        }
    }
    apply_dwm_insets(raw, (0, 0, 0, 0))
}

/// Computes invisible DWM shadow border margins `(left, top, right, bottom)` so `SetWindowPos`
/// places the visible frame flush against the exact AeroSpace layout rect. Uses a per-`(HWND, DPI, is_zoomed)`
/// cache whenever `DWMWA_EXTENDED_FRAME_BOUNDS` lags behind a recent async move.
pub(crate) unsafe fn dwm_border_insets_for_hwnd(hwnd: HWND) -> (i32, i32, i32, i32) {
    dwm_border_insets(hwnd)
}

unsafe fn dwm_border_insets(hwnd: HWND) -> (i32, i32, i32, i32) {
    let dpi = GetDpiForWindow(hwnd);
    let is_zoomed = IsZoomed(hwnd).as_bool();
    let key = (hwnd.0 as isize, dpi, is_zoomed);
    let mut raw = RECT::default();
    let mut ext = RECT::default();
    if GetWindowRect(hwnd, &mut raw).is_ok()
        && DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
    {
        if let Some(insets) = validate_dwm_insets(raw, ext) {
            if let Ok(mut cache) = insets_cache().lock() {
                if cache.len() > 256 {
                    cache.clear();
                }
                cache.insert(key, insets);
            }
            return insets;
        }
    }
    if let Ok(cache) = insets_cache().lock() {
        if let Some(&cached) = cache.get(&key) {
            return cached;
        }
    }
    (0, 0, 0, 0)
}

/// Returns an X coordinate strictly past the rightmost edge of the entire virtual desktop
/// so parked Niri columns never bleed onto secondary monitors while keeping their DWM surfaces warm.
pub fn offscreen_park_x() -> i32 {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920);
        vx + vw + 240
    }
}

/// Moves a window off-screen past the virtual desktop without hiding it (`SW_HIDE`), preserving
/// its DWM compositor surface so scrolling back to it is instant. Pre-applies `target_rect`'s size
/// asynchronously when provided so the warm surface already matches its Niri column dimensions.
pub fn park_window_offscreen(window_id: WindowId, target_rect: Rect) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let (bl, bt, br, bb) = dwm_border_insets(hwnd);
        let x = offscreen_park_x() - bl;
        let y = target_rect.y.round() as i32 - bt;
        let w = (target_rect.width.round() as i32 + bl + br).max(1);
        let h = (target_rect.height.round() as i32 + bt + bb).max(1);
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
}

/// If a window is currently parked past the virtual desktop (e.g. after a crash or shutdown from
/// Niri mode), restores it back onto the primary display without resizing it.
pub fn ensure_window_onscreen(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let mut raw = RECT::default();
        if GetWindowRect(hwnd, &mut raw).is_ok() && raw.left >= offscreen_park_x() - 300 {
            let _ = SetWindowPos(
                hwnd,
                HWND(std::ptr::null_mut()),
                80,
                80,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

pub fn dwm_flush() {
    unsafe {
        let _ = DwmFlush();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsWindowLiveState {
    pub exists: bool,
    pub is_visible: bool,
    pub is_iconic: bool,
}

pub fn probe_window_live_state(window_id: WindowId) -> OsWindowLiveState {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return OsWindowLiveState {
                exists: false,
                is_visible: false,
                is_iconic: false,
            };
        }
        OsWindowLiveState {
            exists: true,
            is_visible: IsWindowVisible(hwnd).as_bool(),
            is_iconic: IsIconic(hwnd).as_bool(),
        }
    }
}

pub fn is_window_visible(window_id: WindowId) -> bool {
    let hwnd = hwnd_from_id(window_id);
    unsafe { IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() }
}

/// Applies layout rects to multiple windows in a single atomic `DeferWindowPos` batch.
/// When `bring_to_top` is true (e.g. workspace switch), places each window at `HWND_TOP` in
/// slice order so the newly visible workspace covers the previous workspace before it parks.
/// Returns any `WindowId` rejected by Windows (such as UIPI elevated windows).
pub fn batch_set_window_rects(items: &[(WindowId, Rect)], bring_to_top: bool) -> Vec<WindowId> {
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 && !bring_to_top {
        let (wid, rect) = items[0];
        return if set_window_rect(wid, rect) {
            Vec::new()
        } else {
            vec![wid]
        };
    }

    unsafe {
        let mut prepared: Vec<(WindowId, HWND, i32, i32, i32, i32)> =
            Vec::with_capacity(items.len());
        for &(wid, rect) in items {
            let hwnd = hwnd_from_id(wid);
            if !IsWindow(hwnd).as_bool() {
                continue;
            }
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let (bl, bt, br, bb) = dwm_border_insets(hwnd);
            let x = rect.x.round() as i32 - bl;
            let y = rect.y.round() as i32 - bt;
            let w = (rect.width.round() as i32 + bl + br).max(1);
            let h = (rect.height.round() as i32 + bt + bb).max(1);
            prepared.push((wid, hwnd, x, y, w, h));
        }

        if prepared.is_empty() {
            return Vec::new();
        }

        let insert_after = if bring_to_top {
            HWND_TOP
        } else {
            HWND(std::ptr::null_mut())
        };
        let flags = if bring_to_top {
            SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
        } else {
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
        };

        if let Ok(mut hdwp) = BeginDeferWindowPos(prepared.len() as i32) {
            let mut ok = true;
            for &(_, hwnd, x, y, w, h) in &prepared {
                match DeferWindowPos(hdwp, hwnd, insert_after, x, y, w, h, flags) {
                    Ok(next) => hdwp = next,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && EndDeferWindowPos(hdwp).is_ok() {
                return Vec::new();
            }
        }

        let mut failed = Vec::new();
        for &(wid, hwnd, x, y, w, h) in &prepared {
            if SetWindowPos(hwnd, insert_after, x, y, w, h, flags).is_err() {
                failed.push(wid);
            }
        }
        failed
    }
}

/// Parks multiple windows off-screen past the virtual desktop in one atomic `DeferWindowPos` batch
/// without calling `SW_HIDE`, keeping Chromium/Electron DWM surfaces warm for zero-flash switches.
pub fn batch_park_windows_offscreen(items: &[(WindowId, Option<Rect>)]) {
    if items.is_empty() {
        return;
    }
    let park_x = offscreen_park_x();
    unsafe {
        let mut prepared: Vec<(HWND, i32, i32, i32, i32, bool)> = Vec::with_capacity(items.len());
        for &(wid, target_rect) in items {
            let hwnd = hwnd_from_id(wid);
            if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                continue;
            }
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let (bl, bt, br, bb) = dwm_border_insets(hwnd);
            let x = park_x - bl;
            if let Some(r) = target_rect {
                let y = r.y.round() as i32 - bt;
                let w = (r.width.round() as i32 + bl + br).max(1);
                let h = (r.height.round() as i32 + bt + bb).max(1);
                prepared.push((hwnd, x, y, w, h, true));
            } else {
                let mut raw = RECT::default();
                let y = if GetWindowRect(hwnd, &mut raw).is_ok() {
                    raw.top
                } else {
                    48
                };
                prepared.push((hwnd, x, y, 0, 0, false));
            }
        }
        if prepared.is_empty() {
            return;
        }
        if let Ok(mut hdwp) = BeginDeferWindowPos(prepared.len() as i32) {
            let mut ok = true;
            for &(hwnd, x, y, w, h, has_size) in &prepared {
                let flags = if has_size {
                    SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
                } else {
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
                };
                match DeferWindowPos(hdwp, hwnd, HWND_BOTTOM, x, y, w, h, flags) {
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
        for &(hwnd, x, y, w, h, has_size) in &prepared {
            let flags = if has_size {
                SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
            } else {
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS
            };
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, x, y, w, h, flags);
        }
    }
}

/// Applies layout rect to a window asynchronously. Returns `false` if `SetWindowPos` is rejected
/// by Windows (for example UIPI elevated windows), signaling the daemon to demote the window to
/// floating mode instead of leaving a broken tile slot.
pub fn set_window_rect(window_id: WindowId, rect: Rect) -> bool {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return true;
        }
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let (bl, bt, br, bb) = dwm_border_insets(hwnd);
        let x = rect.x.round() as i32 - bl;
        let y = rect.y.round() as i32 - bt;
        let w = (rect.width.round() as i32 + bl + br).max(1);
        let h = (rect.height.round() as i32 + bt + bb).max(1);
        SetWindowPos(
            hwnd,
            HWND(std::ptr::null_mut()),
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
        .is_ok()
    }
}

fn set_dwm_transitions_disabled(hwnd: HWND, disabled: bool) {
    unsafe {
        let val = BOOL(if disabled { 1 } else { 0 });
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &val as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        );
    }
}

fn stop_window_flash(hwnd: HWND) {
    unsafe {
        let info = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_STOP,
            uCount: 0,
            dwTimeout: 0,
        };
        let _ = FlashWindowEx(&info);
    }
}

thread_local! {
    static TASKBAR_LIST: RefCell<Option<ITaskbarList>> = const { RefCell::new(None) };
}

fn with_taskbar_list(f: impl FnOnce(&ITaskbarList)) {
    TASKBAR_LIST.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if let Ok(tb) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
                    if tb.HrInit().is_ok() {
                        *slot = Some(tb);
                    }
                }
            }
        }
        if let Some(ref tb) = *slot {
            f(tb);
        }
    });
}

/// Removes a window's button from the Windows taskbar without clearing `WS_VISIBLE` (`SW_HIDE`),
/// keeping browser single-instance activation and DWM surfaces intact.
pub fn taskbar_delete_tab(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
            with_taskbar_list(|tb| {
                let _ = tb.DeleteTab(hwnd);
            });
        }
    }
}

/// Restores a window's button on the Windows taskbar.
pub fn taskbar_add_tab(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            with_taskbar_list(|tb| {
                let _ = tb.AddTab(hwnd);
            });
        }
    }
}

pub fn show_window(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            set_dwm_transitions_disabled(hwnd, true);
            if !IsWindowVisible(hwnd).as_bool() {
                let cmd = if IsIconic(hwnd).as_bool() {
                    SW_SHOWMINNOACTIVE
                } else {
                    SW_SHOWNOACTIVATE
                };
                let _ = ShowWindowAsync(hwnd, cmd);
            }
            taskbar_add_tab(window_id);
            stop_window_flash(hwnd);
        }
    }
}

pub fn hide_window(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
            set_dwm_transitions_disabled(hwnd, true);
            stop_window_flash(hwnd);
            batch_park_windows_offscreen(&[(window_id, None)]);
            taskbar_delete_tab(window_id);
        }
    }
}

pub fn restore_window_transitions(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            set_dwm_transitions_disabled(hwnd, false);
        }
    }
}

unsafe fn activate_hwnd(hwnd: HWND, bring_to_top: bool) {
    let fg = GetForegroundWindow();
    if fg == hwnd {
        stop_window_flash(hwnd);
        return;
    }

    // Send a no-op unassigned key-up event + AllowSetForegroundWindow so Windows grants
    // foreground activation on the first attempt without triggering a red taskbar flash.
    let dummy = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let _ = SendInput(&[dummy], size_of::<INPUT>() as i32);
    let _ = AllowSetForegroundWindow(ASFW_ANY);

    let cur_tid = GetCurrentThreadId();
    let fg_tid = if !fg.0.is_null() {
        GetWindowThreadProcessId(fg, None)
    } else {
        0
    };
    let target_tid = GetWindowThreadProcessId(hwnd, None);

    let attached_fg =
        fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
    let attached_target = target_tid != 0
        && target_tid != cur_tid
        && target_tid != fg_tid
        && AttachThreadInput(cur_tid, target_tid, true).as_bool();

    if bring_to_top {
        let _ = BringWindowToTop(hwnd);
    }
    let _ = SetForegroundWindow(hwnd);

    if attached_target {
        let _ = AttachThreadInput(cur_tid, target_tid, false);
    }
    if attached_fg {
        let _ = AttachThreadInput(cur_tid, fg_tid, false);
    }

    stop_window_flash(hwnd);
}

pub fn focus_window(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        activate_hwnd(hwnd, true);
    }
}

static EMPTY_FOCUS_SINK_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn empty_focus_sink_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_empty_focus_sink_hwnd() -> HWND {
    let existing = EMPTY_FOCUS_SINK_HWND.load(Ordering::Acquire);
    if existing != 0 {
        let hwnd = HWND(existing as *mut c_void);
        if unsafe { IsWindow(hwnd).as_bool() } {
            return hwnd;
        }
    }

    let (tx, rx) = mpsc::channel::<isize>();
    thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = WNDCLASSW {
            lpfnWndProc: Some(empty_focus_sink_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("AeroSpaceEmptyFocus"),
            ..Default::default()
        };
        let _ = RegisterClassW(&cls);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            w!("AeroSpaceEmptyFocus"),
            w!("AeroSpaceEmptyFocus"),
            WS_POPUP | WS_VISIBLE,
            offscreen_park_x(),
            0,
            1,
            1,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .unwrap_or_default();
        if !hwnd.0.is_null() {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        }
        let raw = hwnd.0 as isize;
        EMPTY_FOCUS_SINK_HWND.store(raw, Ordering::Release);
        let _ = tx.send(raw);
        if raw == 0 {
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        EMPTY_FOCUS_SINK_HWND.store(0, Ordering::Release);
    });

    let raw = rx.recv().unwrap_or(0);
    HWND(raw as *mut c_void)
}

/// Transfers OS foreground focus to a dedicated 1x1 transparent `AeroSpaceEmptyFocus` sink window
/// at the top of the normal Z-order when switching to an empty workspace. Unlike `Progman`,
/// Windows returns foreground back to this sink when Start Menu or an app launcher closes,
/// preventing involuntary bounce back to an inactive workspace's window.
pub fn focus_empty_workspace() {
    let sink = ensure_empty_focus_sink_hwnd();
    unsafe {
        if !sink.0.is_null() && IsWindow(sink).as_bool() {
            activate_hwnd(sink, true);
        }
    }
}

pub fn close_window(window_id: WindowId) {
    let hwnd = hwnd_from_id(window_id);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn get_foreground_window() -> Option<WindowId> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            None
        } else {
            Some(id_from_hwnd(hwnd))
        }
    }
}

pub fn get_cursor_pos() -> Point {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            Point::new(pt.x as f64, pt.y as f64)
        } else {
            Point::default()
        }
    }
}

pub fn set_cursor_pos(point: Point) {
    let tx = point.x.round() as i32;
    let ty = point.y.round() as i32;
    unsafe {
        let _ = SetCursorPos(tx, ty);
        let mut actual = POINT::default();
        if GetCursorPos(&mut actual).is_ok() && (actual.x != tx || actual.y != ty) {
            let _ = SetCursorPos(tx, ty);
        }
    }
}

fn rect_from_win32(r: RECT) -> Rect {
    Rect::new(
        r.left as f64,
        r.top as f64,
        (r.right - r.left) as f64,
        (r.bottom - r.top) as f64,
    )
}
