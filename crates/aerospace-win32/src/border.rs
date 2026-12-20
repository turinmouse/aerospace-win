use crate::windows_api::{hwnd_from_id, try_get_dwm_extended_frame_bounds};
use aerospace_core::config::FocusedBorderConfig;
use aerospace_core::model::{Rect, WindowId};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Mutex};
use std::thread;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromWindow, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetWindow,
    GetWindowLongW, IsIconic, IsWindow, IsWindowVisible, KillTimer, PostMessageW, PostQuitMessage,
    RegisterClassW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, MSG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WM_APP, WM_DESTROY,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

const WM_BORDER_SYNC: u32 = WM_APP + 10;
const WM_BORDER_SHUTDOWN: u32 = WM_APP + 11;
const TIMER_ID_POLL: usize = 1;
const POLL_INTERVAL_MS: u32 = 40;

#[derive(Debug, Clone, PartialEq)]
struct BorderTarget {
    window_id: Option<WindowId>,
    config: FocusedBorderConfig,
    wm_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct RenderedState {
    target_hwnd: isize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
    width: u32,
    radius: u32,
    visible: bool,
}

struct BorderThreadState {
    desired: Arc<Mutex<BorderTarget>>,
    rendered: RenderedState,
    was_topmost: bool,
}

#[derive(Clone)]
pub struct BorderSyncHandle {
    overlay_hwnd: Arc<Mutex<isize>>,
}

impl BorderSyncHandle {
    pub fn sync_now(&self) {
        if let Ok(raw) = self.overlay_hwnd.lock() {
            if *raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(*raw as *mut c_void),
                        WM_BORDER_SYNC,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}

pub struct BorderController {
    desired: Arc<Mutex<BorderTarget>>,
    overlay_hwnd: Arc<Mutex<isize>>,
}

impl BorderController {
    pub fn sync_handle(&self) -> BorderSyncHandle {
        BorderSyncHandle {
            overlay_hwnd: Arc::clone(&self.overlay_hwnd),
        }
    }

    pub fn start(initial_config: FocusedBorderConfig) -> Self {
        let desired = Arc::new(Mutex::new(BorderTarget {
            window_id: None,
            config: initial_config,
            wm_enabled: true,
        }));
        let overlay_hwnd = Arc::new(Mutex::new(0isize));

        let desired_bg = Arc::clone(&desired);
        let hwnd_bg = Arc::clone(&overlay_hwnd);

        thread::spawn(move || unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("AeroSpaceWinBorderWindow");

            let wc = WNDCLASSW {
                lpfnWndProc: Some(border_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&wc);

            let state = Box::new(BorderThreadState {
                desired: desired_bg,
                rendered: RenderedState::default(),
                was_topmost: false,
            });
            let state_ptr = Box::into_raw(state);

            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("AeroSpaceFocusedBorder"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinstance,
                Some(state_ptr as *const c_void),
            );

            let Ok(hwnd) = hwnd else {
                let _ = Box::from_raw(state_ptr);
                tracing::error!("Failed to create focused border overlay window");
                return;
            };

            if let Ok(mut guard) = hwnd_bg.lock() {
                *guard = hwnd.0 as isize;
            }

            let _ = SetTimer(hwnd, TIMER_ID_POLL, POLL_INTERVAL_MS, None);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = KillTimer(hwnd, TIMER_ID_POLL);
            let _ = DestroyWindow(hwnd);
            let _ = Box::from_raw(state_ptr);
        });

        Self {
            desired,
            overlay_hwnd,
        }
    }

    pub fn update(
        &self,
        window_id: Option<WindowId>,
        config: &FocusedBorderConfig,
        wm_enabled: bool,
    ) {
        if let Ok(mut guard) = self.desired.lock() {
            guard.window_id = window_id;
            guard.config = config.clone();
            guard.wm_enabled = wm_enabled;
        }
        if let Ok(raw) = self.overlay_hwnd.lock() {
            if *raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(*raw as *mut c_void),
                        WM_BORDER_SYNC,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(raw) = self.overlay_hwnd.lock() {
            if *raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(*raw as *mut c_void),
                        WM_BORDER_SHUTDOWN,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}

impl Drop for BorderController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

unsafe extern "system" fn border_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA, WM_NCCREATE,
    };

    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut BorderThreadState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_BORDER_SYNC | WM_TIMER => {
            sync_border_window(hwnd, state);
            LRESULT(0)
        }
        WM_BORDER_SHUTDOWN => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn sync_border_window(overlay: HWND, state: &mut BorderThreadState) {
    let desired = match state.desired.lock() {
        Ok(g) => g.clone(),
        Err(_) => return,
    };

    let hide = |state: &mut BorderThreadState| {
        if state.rendered.visible {
            let _ = ShowWindow(overlay, SW_HIDE);
            state.rendered.visible = false;
        }
    };

    if !desired.wm_enabled || !desired.config.enabled {
        hide(state);
        return;
    }

    let Some(wid) = desired.window_id else {
        hide(state);
        return;
    };

    let target = hwnd_from_id(wid);
    if target.0.is_null()
        || !IsWindow(target).as_bool()
        || !IsWindowVisible(target).as_bool()
        || IsIconic(target).as_bool()
    {
        hide(state);
        return;
    }

    let Some(rect) = try_get_dwm_extended_frame_bounds(target) else {
        hide(state);
        return;
    };
    let x = rect.x.round() as i32;
    let y = rect.y.round() as i32;
    let w = rect.width.round() as i32;
    let h = rect.height.round() as i32;
    if w < 8 || h < 8 {
        hide(state);
        return;
    }

    if !desired.config.show_in_fullscreen && is_window_native_fullscreen(target, rect) {
        hide(state);
        return;
    }

    let target_is_topmost = (GetWindowLongW(target, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
    let dpi = GetDpiForWindow(target);
    let dpi_scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
    let scaled_width = ((desired.config.width as f32 * dpi_scale).round() as u32).max(1);
    let scaled_radius = (desired.config.radius as f32 * dpi_scale).round() as u32;

    let needs_redraw = !state.rendered.visible
        || state.rendered.w != w
        || state.rendered.h != h
        || state.rendered.color != desired.config.color
        || state.rendered.width != scaled_width
        || state.rendered.radius != scaled_radius;

    let needs_move = needs_redraw
        || state.rendered.x != x
        || state.rendered.y != y
        || state.rendered.target_hwnd != target.0 as isize;

    if needs_redraw {
        let pixels = render_rounded_border_bgra(
            w as usize,
            h as usize,
            scaled_width,
            scaled_radius,
            desired.config.color,
            235,
        );
        apply_layered_bitmap(overlay, x, y, w, h, &pixels);
    }

    if needs_move || state.was_topmost != target_is_topmost {
        sync_pos_and_z_order(overlay, target, x, y, w, h, target_is_topmost, state.was_topmost);
        state.was_topmost = target_is_topmost;
    }

    state.rendered = RenderedState {
        target_hwnd: target.0 as isize,
        x,
        y,
        w,
        h,
        color: desired.config.color,
        width: scaled_width,
        radius: scaled_radius,
        visible: true,
    };
}

#[allow(clippy::too_many_arguments)]
unsafe fn sync_pos_and_z_order(
    overlay: HWND,
    target: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    target_is_topmost: bool,
    was_topmost: bool,
) {
    if target_is_topmost {
        let _ = SetWindowPos(
            overlay,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        return;
    }

    if was_topmost {
        let _ = SetWindowPos(
            overlay,
            HWND_NOTOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    // Place overlay right above `target` in Z-order without covering popups or menus opened above it.
    let mut prev = GetWindow(target, GW_HWNDPREV).unwrap_or(HWND(std::ptr::null_mut()));
    if prev == overlay {
        prev = GetWindow(prev, GW_HWNDPREV).unwrap_or(HWND(std::ptr::null_mut()));
    }
    let insert_after = if prev.0.is_null() { HWND_TOP } else { prev };
    let _ = SetWindowPos(
        overlay,
        insert_after,
        x,
        y,
        w,
        h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
}

unsafe fn apply_layered_bitmap(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bgra: &[u8]) {
    let mem_dc = CreateCompatibleDC(HDC::default());
    if mem_dc.is_invalid() {
        return;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(mem_dc);
        return;
    };

    if !bits_ptr.is_null() {
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, bgra.len());
    }

    let old_obj = SelectObject(mem_dc, hbmp);
    let pt_dst = POINT { x, y };
    let size = SIZE { cx: w, cy: h };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let _ = UpdateLayeredWindow(
        hwnd,
        HDC::default(),
        Some(&pt_dst),
        Some(&size),
        mem_dc,
        Some(&pt_src),
        windows::Win32::Foundation::COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );

    SelectObject(mem_dc, old_obj);
    let _ = DeleteObject(hbmp);
    let _ = DeleteDC(mem_dc);
}

/// Renders a hollow, anti-aliased rounded rectangle border into a premultiplied BGRA pixel buffer.
/// Skips interior pixels outside the border band for sub-millisecond rendering at 4K.
pub fn render_rounded_border_bgra(
    width: usize,
    height: usize,
    thickness: u32,
    radius: u32,
    rgb: u32,
    alpha: u8,
) -> Vec<u8> {
    let mut buf = vec![0u8; width * height * 4];
    if width == 0 || height == 0 || thickness == 0 || alpha == 0 {
        return buf;
    }

    let r_c = ((rgb >> 16) & 0xFF) as f32;
    let g_c = ((rgb >> 8) & 0xFF) as f32;
    let b_c = (rgb & 0xFF) as f32;
    let max_alpha = alpha as f32 / 255.0;

    let w_f = width as f32;
    let h_f = height as f32;
    let t = (thickness as f32).min(w_f / 2.0).min(h_f / 2.0);
    let r_out = (radius as f32).min(w_f / 2.0).min(h_f / 2.0);
    let r_in = (r_out - t).max(0.0);

    let cx = w_f / 2.0;
    let cy = h_f / 2.0;
    let half_w = w_f / 2.0;
    let half_h = h_f / 2.0;
    let in_half_w = (half_w - t).max(0.0);
    let in_half_h = (half_h - t).max(0.0);

    // Interior rectangle strictly inside the rounded inner box where coverage is guaranteed 0.
    let margin = (t + r_out).ceil() as usize + 1;
    let skip_x0 = margin.min(width);
    let skip_x1 = width.saturating_sub(margin);
    let skip_y0 = margin.min(height);
    let skip_y1 = height.saturating_sub(margin);

    for y in 0..height {
        let py = (y as f32 + 0.5) - cy;
        let in_y_skip = y >= skip_y0 && y < skip_y1;
        let mut x = 0;
        while x < width {
            if in_y_skip && x == skip_x0 && skip_x0 < skip_x1 {
                x = skip_x1;
                continue;
            }
            let px = (x as f32 + 0.5) - cx;

            let d_out = sd_rounded_box(px, py, half_w, half_h, r_out);
            let d_in = sd_rounded_box(px, py, in_half_w, in_half_h, r_in);

            let cov_out = (0.5 - d_out).clamp(0.0, 1.0);
            let cov_in = (0.5 - d_in).clamp(0.0, 1.0);
            let cov = (cov_out - cov_in).clamp(0.0, 1.0) * max_alpha;

            if cov > 0.0 {
                let a = (cov * 255.0).round() as u8;
                let idx = (y * width + x) * 4;
                buf[idx] = (b_c * cov).round() as u8;
                buf[idx + 1] = (g_c * cov).round() as u8;
                buf[idx + 2] = (r_c * cov).round() as u8;
                buf[idx + 3] = a;
            }
            x += 1;
        }
    }

    buf
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - (bx - r);
    let qy = py.abs() - (by - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

unsafe fn is_window_native_fullscreen(hwnd: HWND, win_rect: Rect) -> bool {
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

/// Detects native OS / browser HTML5 / F11 fullscreen windows covering the entire monitor.
/// When a taskbar is visible (`mon_rect != work_rect`), any window covering `mon_rect` (including
/// the taskbar band) is fullscreen; when taskbar is auto-hidden (`mon_rect == work_rect`), requires
/// borderless fullscreen (`!has_thickframe`).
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
