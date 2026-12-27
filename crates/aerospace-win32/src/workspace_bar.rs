use crate::monitors::enumerate_visible_taskbars;
use crate::tray::TrayAction;
use aerospace_core::config::{WorkspaceBarConfig, WorkspaceBarPosition};
use aerospace_core::model::Rect;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::thread::{self, JoinHandle};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB,
    BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    FW_MEDIUM, FW_SEMIBOLD, HBITMAP, HDC, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetWindow,
    IsWindow, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, GW_CHILD,
    HWND_MESSAGE, HWND_TOP, IDC_ARROW, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOREDRAW, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_POPUP,
};

const WM_SYNC_BAR: u32 = WM_APP + 201;
const WM_SHUTDOWN_BAR: u32 = WM_APP + 202;
const WM_FORCE_SYNC_BAR: u32 = WM_APP + 204;
const WM_MOUSELEAVE: u32 = 0x02A3;
const HEALTH_TIMER_ID: usize = 1;
const HEALTH_INTERVAL_MS: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceChipState {
    Focused,
    Visible,
    Occupied,
    Empty,
    Separator,
    ModeBadge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBarItem {
    pub label: String,
    pub workspace_target: Option<String>,
    pub state: WorkspaceChipState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorBarSpec {
    pub monitor_id: usize,
    pub monitor_rect: Rect,
    pub items: Vec<WorkspaceBarItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceBarSnapshot {
    pub enabled: bool,
    pub config: WorkspaceBarConfig,
    pub accent_rgb: u32,
    pub monitors: Vec<MonitorBarSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarChipLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub label: String,
    pub workspace_target: Option<String>,
    pub state: WorkspaceChipState,
}

/// Computes frameless horizontal chip rectangles inside a bar of height `bar_h`.
/// Returns `(total_width, chips)`.
pub fn compute_bar_layout(items: &[WorkspaceBarItem], bar_h: i32) -> (i32, Vec<BarChipLayout>) {
    if items.is_empty() || bar_h <= 0 {
        return (0, Vec::new());
    }
    let gap = (bar_h / 8).clamp(3, 5);
    let chip_h = bar_h.max(20);
    let min_chip_w = (chip_h as f64 * 1.0).round() as i32;
    let char_w = (chip_h as f64 * 0.40).round() as i32;
    let chip_pad_x = (chip_h / 3).clamp(8, 12);

    let mut x = 0;
    let mut chips = Vec::with_capacity(items.len());
    for item in items {
        let width = if item.state == WorkspaceChipState::Separator {
            (bar_h / 3).clamp(11, 15)
        } else {
            let text_w = (item.label.chars().count() as i32) * char_w;
            (text_w + chip_pad_x * 2).max(min_chip_w)
        };
        chips.push(BarChipLayout {
            x,
            y: 0,
            width,
            height: chip_h,
            label: item.label.clone(),
            workspace_target: item.workspace_target.clone(),
            state: item.state,
        });
        x += width + gap;
    }
    let total_w = (x - gap).max(1);
    (total_w, chips)
}

/// Pure click hit-test returning the workspace name for the chip containing `(x, y)`.
pub fn hit_test_bar_chips(chips: &[BarChipLayout], x: i32, y: i32) -> Option<&str> {
    hit_test_bar_chip_index(chips, x, y).and_then(|i| chips[i].workspace_target.as_deref())
}

fn hit_test_bar_chip_index(chips: &[BarChipLayout], x: i32, y: i32) -> Option<usize> {
    chips.iter().position(|c| {
        x >= c.x && x < c.x + c.width && y >= c.y && y < c.y + c.height
    })
}

/// Places the bar vertically centered inside `taskbar_rect` at the configured left/right offset
/// in virtual screen coordinates.
pub fn compute_bar_window_origin(
    taskbar_rect: Rect,
    bar_w: i32,
    bar_h: i32,
    position: WorkspaceBarPosition,
    offset_x: i32,
) -> (i32, i32) {
    let tb_left = taskbar_rect.x.round() as i32;
    let tb_top = taskbar_rect.y.round() as i32;
    let tb_w = taskbar_rect.width.round() as i32;
    let tb_h = taskbar_rect.height.round() as i32;
    let y = tb_top + ((tb_h - bar_h) / 2).max(0);
    let x = match position {
        WorkspaceBarPosition::Left => tb_left + offset_x,
        WorkspaceBarPosition::Right => (tb_left + tb_w - bar_w - offset_x).max(tb_left),
    };
    (x, y)
}

/// Converts the bar origin into parent-client coordinates relative to `taskbar_rect`.
pub fn compute_bar_child_origin(
    taskbar_rect: Rect,
    bar_w: i32,
    bar_h: i32,
    position: WorkspaceBarPosition,
    offset_x: i32,
) -> (i32, i32) {
    let (screen_x, screen_y) =
        compute_bar_window_origin(taskbar_rect, bar_w, bar_h, position, offset_x);
    (
        screen_x - taskbar_rect.x.round() as i32,
        screen_y - taskbar_rect.y.round() as i32,
    )
}

fn find_taskbar_for_monitor(mon_rect: Rect, taskbars: &[(isize, Rect)]) -> Option<(isize, Rect)> {
    let eps = 4.0;
    taskbars.iter().copied().find(|(_, tb)| {
        let cx = tb.center().x;
        let cy = tb.center().y;
        cx >= mon_rect.min_x() - eps
            && cx <= mon_rect.max_x() + eps
            && cy >= mon_rect.min_y() - eps
            && cy <= mon_rect.max_y() + eps
    })
}

fn blend_pixel_over(dst: u32, src_rgb: u32, src_alpha: u8) -> u32 {
    if src_alpha == 0 {
        return dst;
    }
    let sa = src_alpha as u32;
    let inv = 255 - sa;
    let sr = (src_rgb >> 16) & 0xFF;
    let sg = (src_rgb >> 8) & 0xFF;
    let sb = src_rgb & 0xFF;

    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let oa = sa + (da * inv + 127) / 255;
    let or = (sr * sa + 127) / 255 + (dr * inv + 127) / 255;
    let og = (sg * sa + 127) / 255 + (dg * inv + 127) / 255;
    let ob = (sb * sa + 127) / 255 + (db * inv + 127) / 255;
    (oa.min(255) << 24) | (or.min(255) << 16) | (og.min(255) << 8) | ob.min(255)
}

fn rounded_rect_sdf(px: f32, py: f32, w: f32, h: f32, r: f32) -> f32 {
    let hx = w * 0.5 - r;
    let hy = h * 0.5 - r;
    let qx = (px - w * 0.5).abs() - hx;
    let qy = (py - h * 0.5).abs() - hy;
    let out_dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_dist = qx.max(qy).min(0.0);
    out_dist + in_dist - r
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect(
    buf: &mut [u32],
    bw: i32,
    bh: i32,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    radius: f32,
    rgb: u32,
    alpha: u8,
) {
    if w <= 0 || h <= 0 || alpha == 0 {
        return;
    }
    let r = radius.min(w as f32 * 0.5).min(h as f32 * 0.5).max(0.0);
    let sx0 = x0.max(0);
    let sy0 = y0.max(0);
    let x1 = (x0 + w).min(bw);
    let y1 = (y0 + h).min(bh);
    for py in sy0..y1 {
        let ly = (py - y0) as f32 + 0.5;
        for px in sx0..x1 {
            let lx = (px - x0) as f32 + 0.5;
            let d = rounded_rect_sdf(lx, ly, w as f32, h as f32, r);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = (alpha as f32 * cov).round() as u8;
                let idx = (py * bw + px) as usize;
                buf[idx] = blend_pixel_over(buf[idx], rgb, a);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect(
    buf: &mut [u32],
    bw: i32,
    bh: i32,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    radius: f32,
    rgb: u32,
    alpha: u8,
) {
    if w <= 2 || h <= 2 || alpha == 0 {
        return;
    }
    let r = radius.min(w as f32 * 0.5).min(h as f32 * 0.5).max(0.0);
    let sx0 = x0.max(0);
    let sy0 = y0.max(0);
    let x1 = (x0 + w).min(bw);
    let y1 = (y0 + h).min(bh);
    for py in sy0..y1 {
        let ly = (py - y0) as f32 + 0.5;
        for px in sx0..x1 {
            let lx = (px - x0) as f32 + 0.5;
            let d = rounded_rect_sdf(lx, ly, w as f32, h as f32, r);
            let outer = (0.5 - d).clamp(0.0, 1.0);
            let inner = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
            let cov = (outer - inner).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = (alpha as f32 * cov).round() as u8;
                let idx = (py * bw + px) as usize;
                buf[idx] = blend_pixel_over(buf[idx], rgb, a);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn render_text_mask_onto(
    dst: &mut [u32],
    bw: i32,
    bh: i32,
    chip: &BarChipLayout,
    y_offset: i32,
    bold: bool,
    text_rgb: u32,
    text_alpha: u8,
) {
    let cw = chip.width.max(1);
    let ch = chip.height.max(1);
    let hdc = CreateCompatibleDC(HDC::default());
    if hdc.is_invalid() {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cw,
            biHeight: -ch,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = null_mut();
    let hbm = match CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(b) if !bits.is_null() => b,
        _ => {
            let _ = DeleteDC(hdc);
            return;
        }
    };
    let old_bm = SelectObject(hdc, HGDIOBJ(hbm.0));
    std::ptr::write_bytes(bits as *mut u8, 0, (cw * ch * 4) as usize);

    // Matches Windows 11 taskbar clock size (~12 DIPs -> ~17px em-height at 150% DPI / 34px bar).
    let font_h = -((ch as f32 * 0.49).round() as i32).max(12);
    let weight = if bold {
        FW_SEMIBOLD.0 as i32
    } else {
        FW_MEDIUM.0 as i32
    };
    let font = CreateFontW(
        font_h,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        ANTIALIASED_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        w!("Segoe UI Variable Text"),
    );
    let old_font = if !font.is_invalid() {
        SelectObject(hdc, HGDIOBJ(font.0))
    } else {
        HGDIOBJ::default()
    };

    let _ = SetBkMode(hdc, TRANSPARENT);
    let _ = SetTextColor(hdc, COLORREF(0x00FFFFFF));
    let mut wide: Vec<u16> = chip.label.encode_utf16().collect();
    let mut rc = RECT {
        left: 0,
        top: y_offset,
        right: cw,
        bottom: ch + y_offset,
    };
    let _ = DrawTextW(
        hdc,
        &mut wide,
        &mut rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
    );

    let mask = std::slice::from_raw_parts(bits as *const u32, (cw * ch) as usize);
    for ly in 0..ch {
        let dy = chip.y + ly;
        if dy < 0 || dy >= bh {
            continue;
        }
        for lx in 0..cw {
            let dx = chip.x + lx;
            if dx < 0 || dx >= bw {
                continue;
            }
            let raw_cov = ((mask[(ly * cw + lx) as usize] >> 8) & 0xFF) as u32;
            if raw_cov > 0 {
                let cov = ((raw_cov * text_alpha as u32 + 127) / 255) as u8;
                let idx = (dy * bw + dx) as usize;
                dst[idx] = blend_pixel_over(dst[idx], text_rgb, cov);
            }
        }
    }

    if !old_font.0.is_null() {
        SelectObject(hdc, old_font);
    }
    if !font.is_invalid() {
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
    SelectObject(hdc, old_bm);
    let _ = DeleteObject(HGDIOBJ(hbm.0));
    let _ = DeleteDC(hdc);
}

fn read_windows_accent_rgb() -> u32 {
    let mut buf = [0u8; 32];
    let mut size = buf.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if status.is_ok() && size >= 8 {
        // Index 1 (bytes 4..7) is Windows 11 Dark-mode AccentLight2 (exact taskbar pill color).
        let r = buf[4] as u32;
        let g = buf[5] as u32;
        let b = buf[6] as u32;
        (r << 16) | (g << 8) | b
    } else {
        0x4CC2FF
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn paint_bar_window(
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    chips: &[BarChipLayout],
    hovered_idx: Option<usize>,
    accent_rgb: u32,
) {
    let hdc = CreateCompatibleDC(HDC::default());
    if hdc.is_invalid() {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = null_mut();
    let hbm: HBITMAP = match CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(b) if !bits.is_null() => b,
        _ => {
            let _ = DeleteDC(hdc);
            return;
        }
    };
    let old_bm = SelectObject(hdc, HGDIOBJ(hbm.0));
    let buf = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    // Frameless transparent canvas so the bar blends seamlessly into Windows 11's taskbar.
    buf.fill(0);

    let radius = 6.0;
    for (idx, chip) in chips.iter().enumerate() {
        let hovered = hovered_idx == Some(idx) && chip.workspace_target.is_some();
        match chip.state {
            WorkspaceChipState::Focused => {
                let fill_alpha = if hovered { 25 } else { 18 };
                fill_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xFFFFFF,
                    fill_alpha,
                );
                stroke_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xFFFFFF, 22,
                );
                let pill_w = 16.min((chip.width - 10).max(12));
                let pill_x = chip.x + (chip.width - pill_w) / 2;
                let pill_y = chip.y + chip.height - 4;
                fill_rounded_rect(buf, w, h, pill_x, pill_y, pill_w, 3, 1.5, accent_rgb, 255);
                render_text_mask_onto(buf, w, h, chip, -2, true, 0xFFFFFF, 255);
            }
            WorkspaceChipState::Visible => {
                let fill_alpha = if hovered { 18 } else { 11 };
                fill_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xFFFFFF,
                    fill_alpha,
                );
                stroke_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xFFFFFF, 14,
                );
                render_text_mask_onto(buf, w, h, chip, 0, false, 0xEEF2F7, 245);
            }
            WorkspaceChipState::Occupied => {
                // Paint an imperceptible 1/255 alpha hitbox across the full chip rect so
                // ULW_ALPHA hit-testing triggers hover/click anywhere inside the chip border,
                // not only over text glyph pixels.
                let (fill_rgb, fill_alpha) = if hovered {
                    (0xFFFFFF, 16)
                } else {
                    (0x000000, 1)
                };
                fill_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, fill_rgb,
                    fill_alpha,
                );
                let (txt_rgb, txt_alpha) = if hovered {
                    (0xF2F6FA, 250)
                } else {
                    (0xDCE3ED, 235)
                };
                render_text_mask_onto(buf, w, h, chip, 0, false, txt_rgb, txt_alpha);
            }
            WorkspaceChipState::Empty => {
                let (fill_rgb, fill_alpha) = if hovered {
                    (0xFFFFFF, 12)
                } else {
                    (0x000000, 1)
                };
                fill_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, fill_rgb,
                    fill_alpha,
                );
                render_text_mask_onto(buf, w, h, chip, 0, false, 0x9AA5B5, if hovered { 215 } else { 185 });
            }
            WorkspaceChipState::Separator => {
                let line_h = (chip.height as f32 * 0.54).round() as i32;
                let line_x = chip.x + (chip.width - 2) / 2;
                let line_y = chip.y + (chip.height - line_h) / 2;
                fill_rounded_rect(buf, w, h, line_x, line_y, 2, line_h.max(14), 1.0, 0xDCE3ED, 145);
            }
            WorkspaceChipState::ModeBadge => {
                fill_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xEBCB8B, 36,
                );
                stroke_rounded_rect(
                    buf, w, h, chip.x, chip.y, chip.width, chip.height, radius, 0xEBCB8B, 85,
                );
                render_text_mask_onto(buf, w, h, chip, 0, true, 0xEBCB8B, 235);
            }
        }
    }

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
        hdc,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );

    SelectObject(hdc, old_bm);
    let _ = DeleteObject(HGDIOBJ(hbm.0));
    let _ = DeleteDC(hdc);
}

/// Ensures `bar_hwnd` stays as the first child of its parent taskbar (`HWND_TOP`, above
/// Windows 11's `DesktopWindowContentBridge` XAML surface). No-ops when already first child.
unsafe fn ensure_bar_first_child(bar_hwnd: HWND, tb_hwnd: HWND) {
    if bar_hwnd.0.is_null()
        || tb_hwnd.0.is_null()
        || !IsWindow(bar_hwnd).as_bool()
        || !IsWindow(tb_hwnd).as_bool()
    {
        return;
    }
    if GetWindow(tb_hwnd, GW_CHILD).unwrap_or_default() == bar_hwnd {
        return;
    }
    let _ = SetWindowPos(
        bar_hwnd,
        HWND_TOP,
        0,
        0,
        0,
        0,
        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOREDRAW,
    );
}

struct BarWindowState {
    hwnd: HWND,
    taskbar_hwnd: isize,
    taskbar_rect: Rect,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    chips: Vec<BarChipLayout>,
    hovered_idx: Option<usize>,
    tracking_leave: bool,
    accent_rgb: u32,
    visible: bool,
}

struct BarThreadState {
    shared: Arc<BarShared>,
    action_tx: Sender<TrayAction>,
    windows: HashMap<usize, BarWindowState>,
    accent_rgb: u32,
}

struct BarShared {
    snapshot: Mutex<Option<WorkspaceBarSnapshot>>,
    wake_hwnd: AtomicIsize,
}

impl BarShared {
    fn post_wake(&self, msg: u32) {
        let raw = self.wake_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut c_void), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

thread_local! {
    static BAR_STATE: RefCell<Option<BarThreadState>> = const { RefCell::new(None) };
}

unsafe fn sync_bars(ts: &mut BarThreadState, refresh_env: bool) {
    let snap = ts.shared.snapshot.lock().ok().and_then(|g| g.clone());
    let Some(snap) = snap else {
        return;
    };

    if !snap.enabled || !snap.config.enabled {
        for bw in ts.windows.values_mut() {
            if bw.visible {
                let _ = ShowWindow(bw.hwnd, SW_HIDE);
                bw.visible = false;
            }
        }
        return;
    }

    if refresh_env || ts.accent_rgb == 0 {
        ts.accent_rgb = read_windows_accent_rgb();
    }
    let accent_rgb = ts.accent_rgb;

    let need_taskbar_scan = refresh_env
        || snap.monitors.iter().any(|m| {
            ts.windows.get(&m.monitor_id).is_none_or(|bw| {
                bw.taskbar_hwnd == 0 || !IsWindow(HWND(bw.taskbar_hwnd as *mut c_void)).as_bool()
            })
        });
    let scanned_taskbars = if need_taskbar_scan {
        Some(enumerate_visible_taskbars())
    } else {
        None
    };

    let mut active_mon_ids = Vec::with_capacity(snap.monitors.len());

    for mon in &snap.monitors {
        active_mon_ids.push(mon.monitor_id);
        let tb_info = if let Some(ref taskbars) = scanned_taskbars {
            find_taskbar_for_monitor(mon.monitor_rect, taskbars)
        } else {
            ts.windows
                .get(&mon.monitor_id)
                .map(|bw| (bw.taskbar_hwnd, bw.taskbar_rect))
        };
        let Some((tb_hwnd_raw, tb_rect)) = tb_info else {
            if let Some(bw) = ts.windows.get_mut(&mon.monitor_id) {
                if bw.visible {
                    let _ = ShowWindow(bw.hwnd, SW_HIDE);
                    bw.visible = false;
                }
            }
            continue;
        };

        let tb_h = tb_rect.height.round() as i32;
        let bar_h = ((tb_h as f64 * 0.72).round() as i32).clamp(26, (tb_h - 8).max(26));
        let (bar_w, chips) = compute_bar_layout(&mon.items, bar_h);
        if bar_w <= 0 || chips.is_empty() {
            if let Some(bw) = ts.windows.get_mut(&mon.monitor_id) {
                if bw.visible {
                    let _ = ShowWindow(bw.hwnd, SW_HIDE);
                    bw.visible = false;
                }
            }
            continue;
        }

        let (x, y) = compute_bar_child_origin(
            tb_rect,
            bar_w,
            bar_h,
            snap.config.position,
            snap.config.offset_x,
        );

        let needs_recreate = ts.windows.get(&mon.monitor_id).is_some_and(|bw| {
            bw.hwnd.0.is_null()
                || !IsWindow(bw.hwnd).as_bool()
                || bw.taskbar_hwnd != tb_hwnd_raw
        });
        if needs_recreate {
            if let Some(old) = ts.windows.remove(&mon.monitor_id) {
                if !old.hwnd.0.is_null() && IsWindow(old.hwnd).as_bool() {
                    let _ = DestroyWindow(old.hwnd);
                }
            }
        }

        let bw = ts.windows.entry(mon.monitor_id).or_insert_with(|| {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = match CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                w!("AeroSpaceWorkspaceBar"),
                w!("AeroSpaceWorkspaceBar"),
                WS_CHILD | WS_CLIPSIBLINGS,
                x,
                y,
                bar_w,
                bar_h,
                HWND(tb_hwnd_raw as *mut c_void),
                None,
                hinst,
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    tracing::warn!(
                        "workspace_bar: CreateWindowExW failed for monitor {} (tb=0x{:X}): {e}",
                        mon.monitor_id,
                        tb_hwnd_raw
                    );
                    HWND::default()
                }
            };
            BarWindowState {
                hwnd,
                taskbar_hwnd: tb_hwnd_raw,
                taskbar_rect: tb_rect,
                x,
                y,
                w: bar_w,
                h: bar_h,
                chips: Vec::new(),
                hovered_idx: None,
                tracking_leave: false,
                accent_rgb,
                visible: false,
            }
        });

        if bw.hwnd.0.is_null() || !IsWindow(bw.hwnd).as_bool() {
            continue;
        }
        bw.taskbar_hwnd = tb_hwnd_raw;
        bw.taskbar_rect = tb_rect;
        bw.x = x;
        bw.y = y;
        bw.w = bar_w;
        bw.h = bar_h;
        bw.accent_rgb = accent_rgb;
        bw.chips = chips;
        if bw.hovered_idx.is_some_and(|i| i >= bw.chips.len()) {
            bw.hovered_idx = None;
        }
        paint_bar_window(
            bw.hwnd,
            bw.x,
            bw.y,
            bw.w,
            bw.h,
            &bw.chips,
            bw.hovered_idx,
            bw.accent_rgb,
        );
        if !bw.visible {
            let _ = ShowWindow(bw.hwnd, SW_SHOWNOACTIVATE);
            bw.visible = true;
        }
        ensure_bar_first_child(bw.hwnd, HWND(tb_hwnd_raw as *mut c_void));
    }

    ts.windows.retain(|mon_id, bw| {
        if active_mon_ids.contains(mon_id) {
            true
        } else {
            if !bw.hwnd.0.is_null() && IsWindow(bw.hwnd).as_bool() {
                let _ = DestroyWindow(bw.hwnd);
            }
            false
        }
    });
}

unsafe fn check_bars_health(ts: &mut BarThreadState) {
    let any_dead = ts.windows.values().any(|bw| {
        bw.hwnd.0.is_null()
            || !IsWindow(bw.hwnd).as_bool()
            || bw.taskbar_hwnd == 0
            || !IsWindow(HWND(bw.taskbar_hwnd as *mut c_void)).as_bool()
    });
    let expected_monitors = ts
        .shared
        .snapshot
        .lock()
        .ok()
        .and_then(|g| g.as_ref().filter(|s| s.enabled && s.config.enabled).map(|s| s.monitors.len()))
        .unwrap_or(0);
    if any_dead || (expected_monitors > 0 && ts.windows.len() < expected_monitors) {
        sync_bars(ts, true);
        return;
    }
    for bw in ts.windows.values() {
        if bw.visible {
            ensure_bar_first_child(bw.hwnd, HWND(bw.taskbar_hwnd as *mut c_void));
        }
    }
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
                let _ = SetCursor(cursor);
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ref mut ts) = *guard {
                        if let Some(bw) = ts.windows.values_mut().find(|b| b.hwnd == hwnd) {
                            if !bw.tracking_leave {
                                let mut tme = TRACKMOUSEEVENT {
                                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: hwnd,
                                    dwHoverTime: 0,
                                };
                                if TrackMouseEvent(&mut tme).is_ok() {
                                    bw.tracking_leave = true;
                                }
                            }
                            let next_hover = hit_test_bar_chip_index(&bw.chips, x, y);
                            if next_hover != bw.hovered_idx {
                                bw.hovered_idx = next_hover;
                                paint_bar_window(
                                    bw.hwnd,
                                    bw.x,
                                    bw.y,
                                    bw.w,
                                    bw.h,
                                    &bw.chips,
                                    bw.hovered_idx,
                                    bw.accent_rgb,
                                );
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ref mut ts) = *guard {
                        if let Some(bw) = ts.windows.values_mut().find(|b| b.hwnd == hwnd) {
                            bw.tracking_leave = false;
                            if bw.hovered_idx.take().is_some() {
                                paint_bar_window(
                                    bw.hwnd,
                                    bw.x,
                                    bw.y,
                                    bw.w,
                                    bw.h,
                                    &bw.chips,
                                    None,
                                    bw.accent_rgb,
                                );
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            BAR_STATE.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(ref ts) = *guard {
                        if let Some(bw) = ts.windows.values().find(|b| b.hwnd == hwnd) {
                            if let Some(ws) = hit_test_bar_chips(&bw.chips, x, y) {
                                let _ = ts.action_tx.send(TrayAction::SwitchWorkspace(ws.to_string()));
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SYNC_BAR => {
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ref mut ts) = *guard {
                        sync_bars(ts, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_FORCE_SYNC_BAR | WM_SETTINGCHANGE => {
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ref mut ts) = *guard {
                        sync_bars(ts, true);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ref mut ts) = *guard {
                        check_bars_health(ts);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SHUTDOWN_BAR => {
            BAR_STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(ts) = guard.take() {
                        for bw in ts.windows.values() {
                            if !bw.hwnd.0.is_null() && IsWindow(bw.hwnd).as_bool() {
                                let _ = DestroyWindow(bw.hwnd);
                            }
                        }
                    }
                }
            });
            let _ = KillTimer(hwnd, HEALTH_TIMER_ID);
            let _ = DestroyWindow(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct WorkspaceBarController {
    shared: Arc<BarShared>,
    handle: Option<JoinHandle<()>>,
}

impl WorkspaceBarController {
    pub fn start(action_tx: Sender<TrayAction>) -> Self {
        let shared = Arc::new(BarShared {
            snapshot: Mutex::new(None),
            wake_hwnd: AtomicIsize::new(0),
        });
        let shared_bg = Arc::clone(&shared);
        let handle = thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls = WNDCLASSW {
                lpfnWndProc: Some(bar_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: w!("AeroSpaceWorkspaceBar"),
                ..Default::default()
            };
            let _ = RegisterClassW(&cls);

            let wake = CreateWindowExW(
                Default::default(),
                w!("AeroSpaceWorkspaceBar"),
                w!("AeroSpaceWorkspaceBarWake"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                hinst,
                None,
            )
            .unwrap_or_default();

            BAR_STATE.with(|cell| {
                *cell.borrow_mut() = Some(BarThreadState {
                    shared: Arc::clone(&shared_bg),
                    action_tx,
                    windows: HashMap::new(),
                    accent_rgb: read_windows_accent_rgb(),
                });
            });

            shared_bg.wake_hwnd.store(wake.0 as isize, Ordering::Release);
            let _ = SetTimer(wake, HEALTH_TIMER_ID, HEALTH_INTERVAL_MS, None);
            let _ = PostMessageW(wake, WM_FORCE_SYNC_BAR, WPARAM(0), LPARAM(0));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            shared_bg.wake_hwnd.store(0, Ordering::Release);
        });

        Self {
            shared,
            handle: Some(handle),
        }
    }

    pub fn sync(&self, snapshot: WorkspaceBarSnapshot) {
        if let Ok(mut g) = self.shared.snapshot.lock() {
            if g.as_ref() == Some(&snapshot) {
                return;
            }
            *g = Some(snapshot);
        }
        self.shared.post_wake(WM_SYNC_BAR);
    }

    pub fn force_sync(&self, snapshot: WorkspaceBarSnapshot) {
        if let Ok(mut g) = self.shared.snapshot.lock() {
            *g = Some(snapshot);
        }
        self.shared.post_wake(WM_FORCE_SYNC_BAR);
    }

    pub fn shutdown(&mut self) {
        self.shared.post_wake(WM_SHUTDOWN_BAR);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WorkspaceBarController {
    fn drop(&mut self) {
        self.shutdown();
    }
}
