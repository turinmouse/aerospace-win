use aerospace_core::config::CursorTrailConfig;
use aerospace_core::model::Point;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, MonitorFromPoint, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW,
    ShowWindow, TranslateMessage, UpdateLayeredWindow, MSG, PM_REMOVE, SW_HIDE, SW_SHOWNOACTIVATE,
    ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const MIN_JUMP_DISTANCE_PX: f64 = 24.0;
const INITIAL_STEP_SECS: f64 = 1.0 / 120.0;
const STOP_DISTANCE_PX: f64 = 1.5;

/// Exact Kitty `corner_index[2][4]` ordering:
/// 0: (right, top), 1: (right, bottom), 2: (left, bottom), 3: (left, top).
const CORNER_X_IDX: [usize; 4] = [1, 1, 0, 0];
const CORNER_Y_IDX: [usize; 4] = [0, 1, 1, 0];

/// Direct port of Kitty's 4-corner cursor trail physics (`kitty/cursor_trail.c`):
/// each of the 4 cursor rectangle corners independently eases toward its target corner using
/// `step = 1 - 2^(-10 * dt / decay)` where `decay` is interpolated between `decay_slow` and
/// `decay_fast` by the normalized dot product between the move vector and the center-to-corner vector.
#[derive(Debug, Clone)]
pub struct KittyCursorTrail {
    pub corner_x: [f64; 4],
    pub corner_y: [f64; 4],
    pub cursor_edge_x: [f64; 2],
    pub cursor_edge_y: [f64; 2],
    pub needs_render: bool,
}

impl Default for KittyCursorTrail {
    fn default() -> Self {
        Self {
            corner_x: [0.0; 4],
            corner_y: [0.0; 4],
            cursor_edge_x: [0.0; 2],
            cursor_edge_y: [0.0; 2],
            needs_render: false,
        }
    }
}

impl KittyCursorTrail {
    pub fn trigger(&mut self, from: Point, to: Point, cursor_w: f64, cursor_h: f64) -> bool {
        if from.distance_to(to) < MIN_JUMP_DISTANCE_PX {
            return false;
        }
        let w = cursor_w.max(2.0);
        let h = cursor_h.max(2.0);
        // Snap anchor points to the exact integer screen pixel used by SetCursorPos so the
        // quad's top-left corner aligns pixel-for-pixel with the cursor arrow tip.
        let from_x0 = from.x.round();
        let from_y0 = from.y.round();
        let to_x0 = to.x.round();
        let to_y0 = to.y.round();

        if !self.needs_render {
            let from_x = [from_x0, from_x0 + w];
            let from_y = [from_y0, from_y0 + h];
            for i in 0..4 {
                self.corner_x[i] = from_x[CORNER_X_IDX[i]];
                self.corner_y[i] = from_y[CORNER_Y_IDX[i]];
            }
        }

        self.cursor_edge_x = [to_x0, to_x0 + w];
        self.cursor_edge_y = [to_y0, to_y0 + h];
        self.needs_render = true;
        true
    }

    pub fn max_remaining_distance(&self) -> f64 {
        let mut max_d = 0.0f64;
        for i in 0..4 {
            let dx = self.cursor_edge_x[CORNER_X_IDX[i]] - self.corner_x[i];
            let dy = self.cursor_edge_y[CORNER_Y_IDX[i]] - self.corner_y[i];
            let d = dx.hypot(dy);
            if d > max_d {
                max_d = d;
            }
        }
        max_d
    }

    /// Computes frame opacity: stays at full `base_opacity` while the trail is in flight all the
    /// way into the cursor arrow tip, then smoothly dissolves as the trailing corners converge so
    /// no static block lingers under the cursor.
    pub fn effective_opacity(&self, base_opacity: u8) -> u8 {
        if !self.needs_render || base_opacity == 0 {
            return 0;
        }
        let max_rem = self.max_remaining_distance();
        if max_rem <= STOP_DISTANCE_PX {
            return 0;
        }
        let cursor_diag = (self.cursor_edge_x[1] - self.cursor_edge_x[0])
            .hypot(self.cursor_edge_y[1] - self.cursor_edge_y[0]);
        let fade_dist = (cursor_diag * 1.1).max(20.0);
        if max_rem >= fade_dist {
            return base_opacity;
        }
        let u = ((max_rem - STOP_DISTANCE_PX) / (fade_dist - STOP_DISTANCE_PX)).clamp(0.0, 1.0);
        let smooth = u * u * (3.0 - 2.0 * u);
        ((base_opacity as f64) * smooth).round() as u8
    }

    pub fn step(&mut self, dt_secs: f64, decay_fast_ms: u32, decay_slow_ms: u32) -> bool {
        if !self.needs_render {
            return false;
        }

        let decay_fast = (decay_fast_ms.max(10) as f64) / 1000.0;
        let decay_slow = (decay_slow_ms.max(decay_fast_ms) as f64) / 1000.0;
        let dt = dt_secs.clamp(0.0005, 0.05);

        let center_x = (self.cursor_edge_x[0] + self.cursor_edge_x[1]) * 0.5;
        let center_y = (self.cursor_edge_y[0] + self.cursor_edge_y[1]) * 0.5;
        let diag_half =
            ((self.cursor_edge_x[1] - self.cursor_edge_x[0]).hypot(
                self.cursor_edge_y[1] - self.cursor_edge_y[0],
            ) * 0.5)
                .max(1e-6);

        let mut dx = [0.0f64; 4];
        let mut dy = [0.0f64; 4];
        let mut dot = [0.0f64; 4];

        for i in 0..4 {
            let tx = self.cursor_edge_x[CORNER_X_IDX[i]];
            let ty = self.cursor_edge_y[CORNER_Y_IDX[i]];
            dx[i] = tx - self.corner_x[i];
            dy[i] = ty - self.corner_y[i];
            if dx[i].abs() < 1e-6 && dy[i].abs() < 1e-6 {
                dx[i] = 0.0;
                dy[i] = 0.0;
                dot[i] = 0.0;
                continue;
            }
            let d_norm = dx[i].hypot(dy[i]);
            dot[i] = (dx[i] * (tx - center_x) + dy[i] * (ty - center_y)) / diag_half / d_norm;
        }

        let mut min_dot = f64::MAX;
        let mut max_dot = f64::MIN;
        for &d in &dot {
            if d < min_dot {
                min_dot = d;
            }
            if d > max_dot {
                max_dot = d;
            }
        }

        for i in 0..4 {
            if (dx[i] == 0.0 && dy[i] == 0.0) || min_dot == f64::MAX {
                continue;
            }
            let decay = if (max_dot - min_dot).abs() < 1e-9 {
                decay_slow
            } else {
                decay_slow + (decay_fast - decay_slow) * (dot[i] - min_dot) / (max_dot - min_dot)
            };
            let step = 1.0 - (-10.0 * dt / decay).exp2();
            self.corner_x[i] += dx[i] * step;
            self.corner_y[i] += dy[i] * step;
        }

        let still_moving = self.max_remaining_distance() >= STOP_DISTANCE_PX;
        self.needs_render = still_moving;
        still_moving
    }
}

#[derive(Debug, Clone)]
struct PendingJump {
    from: Point,
    to: Point,
    config: CursorTrailConfig,
}

#[derive(Default)]
struct SharedSignal {
    pending: Option<PendingJump>,
    shutdown: bool,
}

/// Persistent top-down 32-bit BGRA DIBSection reused across animation frames to avoid
/// per-frame GDI allocation, heap allocation, and memcpy.
struct PersistentDib {
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    cap_w: usize,
    cap_h: usize,
    dirty_rows: Vec<(usize, usize)>,
}

impl PersistentDib {
    unsafe fn new() -> Option<Self> {
        let mem_dc = CreateCompatibleDC(HDC::default());
        if mem_dc.is_invalid() {
            return None;
        }
        Some(Self {
            mem_dc,
            hbmp: HBITMAP::default(),
            old_obj: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
            cap_w: 0,
            cap_h: 0,
            dirty_rows: Vec::new(),
        })
    }

    unsafe fn ensure_capacity(&mut self, need_w: usize, need_h: usize) -> bool {
        if need_w <= self.cap_w && need_h <= self.cap_h && !self.bits.is_null() {
            return true;
        }
        let new_w = need_w.max(self.cap_w).next_power_of_two().clamp(64, 8192);
        let new_h = need_h.max(self.cap_h).next_power_of_two().clamp(64, 8192);

        if !self.hbmp.is_invalid() {
            SelectObject(self.mem_dc, self.old_obj);
            let _ = DeleteObject(self.hbmp);
            self.hbmp = HBITMAP::default();
            self.bits = std::ptr::null_mut();
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: new_w as i32,
                biHeight: -(new_h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let Ok(hbmp) =
            CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            return false;
        };
        if bits_ptr.is_null() {
            let _ = DeleteObject(hbmp);
            return false;
        }

        self.old_obj = SelectObject(self.mem_dc, hbmp);
        self.hbmp = hbmp;
        self.bits = bits_ptr as *mut u32;
        self.cap_w = new_w;
        self.cap_h = new_h;
        self.dirty_rows.clear();
        self.dirty_rows.resize(new_h, (0, 0));
        // Zero newly created DIB once.
        std::ptr::write_bytes(self.bits, 0, new_w * new_h);
        true
    }

    /// Clears only the exact horizontal pixel spans written during the previous frame.
    unsafe fn clear_previous_spans(&mut self) {
        let stride = self.cap_w;
        for (row, &(x0, x1)) in self.dirty_rows.iter().enumerate() {
            if x1 > x0 {
                let ptr = self.bits.add(row * stride + x0);
                std::ptr::write_bytes(ptr, 0, x1 - x0);
            }
        }
        self.dirty_rows.fill((0, 0));
    }

    unsafe fn slice_mut(&mut self) -> &mut [u32] {
        std::slice::from_raw_parts_mut(self.bits, self.cap_w * self.cap_h)
    }
}

impl Drop for PersistentDib {
    fn drop(&mut self) {
        unsafe {
            if !self.hbmp.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(self.hbmp);
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

pub struct CursorTrailController {
    signal: Arc<(Mutex<SharedSignal>, Condvar)>,
}

impl CursorTrailController {
    pub fn start() -> Self {
        let signal = Arc::new((Mutex::new(SharedSignal::default()), Condvar::new()));
        let signal_bg = Arc::clone(&signal);

        thread::spawn(move || unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            run_vsync_trail_loop(signal_bg);
        });

        Self { signal }
    }

    pub fn trigger(&self, from: Point, to: Point, config: &CursorTrailConfig) {
        if !config.enabled || from.distance_to(to) < MIN_JUMP_DISTANCE_PX {
            return;
        }
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(PendingJump {
                from,
                to,
                config: config.clone(),
            });
            cvar.notify_one();
        }
    }

    pub fn shutdown(&self) {
        let (lock, cvar) = &*self.signal;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            cvar.notify_one();
        }
    }
}

impl Drop for CursorTrailController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

unsafe fn run_vsync_trail_loop(signal: Arc<(Mutex<SharedSignal>, Condvar)>) {
    let hinstance = GetModuleHandleW(None).unwrap_or_default();
    let class_name = w!("AeroSpaceWinCursorTrailWindow");

    let wc = WNDCLASSW {
        lpfnWndProc: Some(trail_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    RegisterClassW(&wc);

    let Ok(hwnd) = CreateWindowExW(
        WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TOPMOST,
        class_name,
        w!("AeroSpaceCursorTrail"),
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
        tracing::error!("Failed to create cursor trail overlay window");
        return;
    };

    let Some(mut dib) = PersistentDib::new() else {
        let _ = DestroyWindow(hwnd);
        return;
    };

    let mut trail = KittyCursorTrail::default();
    let mut config = CursorTrailConfig::default();
    let mut visible = false;
    let mut last_tick = Instant::now();

    let (lock, cvar) = &*signal;

    'outer: loop {
        // When idle, park on Condvar (0% CPU) until a new jump or shutdown arrives.
        let incoming = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break 'outer,
            };
            while !trail.needs_render && guard.pending.is_none() && !guard.shutdown {
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => break 'outer,
                };
            }
            if guard.shutdown {
                break 'outer;
            }
            guard.pending.take()
        };

        let mut just_triggered = false;
        if let Some(j) = incoming {
            config = j.config;
            let dpi_scale = dpi_scale_at_point(j.to) as f64;
            // Match standard Windows arrow proportions (12x18 at 96 DPI, 18x27 at 144 DPI).
            let cursor_w = (config.size as f64 * 0.75 * dpi_scale).round().max(4.0);
            let cursor_h = (config.size as f64 * 1.125 * dpi_scale).round().max(6.0);
            if trail.trigger(j.from, j.to, cursor_w, cursor_h) {
                just_triggered = true;
            }
        }

        if !trail.needs_render {
            continue;
        }

        pump_pending_messages(hwnd);

        let now = Instant::now();
        let dt = if just_triggered {
            INITIAL_STEP_SECS
        } else {
            now.duration_since(last_tick).as_secs_f64()
        };
        last_tick = now;

        if trail.step(dt, config.decay_fast_ms, config.decay_slow_ms) {
            let eff_opacity = trail.effective_opacity(config.opacity);
            if eff_opacity > 0 {
                present_quad_direct(hwnd, &mut dib, &trail, config.color, eff_opacity, &mut visible);
                // Lock 1:1 to DWM compositor VSync (e.g. 120Hz / 144Hz / 160Hz / 240Hz).
                let _ = DwmFlush();
            } else {
                trail.needs_render = false;
                if visible {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    visible = false;
                }
                dib.clear_previous_spans();
            }
        } else {
            if visible {
                let _ = ShowWindow(hwnd, SW_HIDE);
                visible = false;
            }
            dib.clear_previous_spans();
        }
    }

    let _ = ShowWindow(hwnd, SW_HIDE);
    let _ = DestroyWindow(hwnd);
}

unsafe fn pump_pending_messages(hwnd: HWND) {
    let mut msg = MSG::default();
    while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn trail_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn dpi_scale_at_point(p: Point) -> f32 {
    let hmon = MonitorFromPoint(
        POINT {
            x: p.x.round() as i32,
            y: p.y.round() as i32,
        },
        MONITOR_DEFAULTTONEAREST,
    );
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x >= 96 {
        dpi_x as f32 / 96.0
    } else {
        1.0
    }
}

unsafe fn present_quad_direct(
    hwnd: HWND,
    dib: &mut PersistentDib,
    trail: &KittyCursorTrail,
    color: u32,
    opacity: u8,
    visible: &mut bool,
) {
    let min_x = trail
        .corner_x
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .floor() as i32
        - 2;
    let max_x = trail
        .corner_x
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil() as i32
        + 2;
    let min_y = trail
        .corner_y
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .floor() as i32
        - 2;
    let max_y = trail
        .corner_y
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil() as i32
        + 2;

    let w = (max_x - min_x).clamp(2, 8192) as usize;
    let h = (max_y - min_y).clamp(2, 8192) as usize;

    if !dib.ensure_capacity(w, h) {
        return;
    }
    dib.clear_previous_spans();

    let mut local_x = [0.0f32; 4];
    let mut local_y = [0.0f32; 4];
    for i in 0..4 {
        local_x[i] = (trail.corner_x[i] - min_x as f64) as f32;
        local_y[i] = (trail.corner_y[i] - min_y as f64) as f32;
    }
    let stride = dib.cap_w;
    let mut dirty = std::mem::take(&mut dib.dirty_rows);
    render_kitty_quad_into_u32(
        dib.slice_mut(),
        stride,
        w,
        h,
        local_x,
        local_y,
        None,
        color,
        opacity,
        Some(&mut dirty),
    );
    dib.dirty_rows = dirty;

    let pt_dst = POINT { x: min_x, y: min_y };
    let size = SIZE {
        cx: w as i32,
        cy: h as i32,
    };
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
        dib.mem_dc,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );

    if !*visible {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        *visible = true;
    }
}

#[inline]
fn pack_premul_bgra(r: f32, g: f32, b: f32, cov: f32) -> u32 {
    let a = (cov * 255.0).round() as u32;
    let rr = (r * cov).round() as u32;
    let gg = (g * cov).round() as u32;
    let bb = (b * cov).round() as u32;
    (a << 24) | (rr << 16) | (gg << 8) | bb
}

/// Allocates and renders Kitty's 4-corner quad into a premultiplied BGRA `Vec<u8>` (used by unit tests).
pub fn render_kitty_quad_bgra(
    x: [f32; 4],
    y: [f32; 4],
    width: usize,
    height: usize,
    rgb: u32,
    opacity: u8,
) -> Vec<u8> {
    let mut pixels = vec![0u32; width * height];
    render_kitty_quad_into_u32(
        &mut pixels,
        width,
        width,
        height,
        x,
        y,
        None,
        rgb,
        opacity,
        None,
    );
    let mut out = Vec::with_capacity(width * height * 4);
    for px in pixels {
        out.extend_from_slice(&px.to_le_bytes());
    }
    out
}

/// Fast zero-allocation scanline rasterizer for Kitty's 4-corner quad directly into a `u32` BGRA
/// DIB buffer. Optionally masks out the target cursor rectangle (matching Kitty `trail.slang`)
/// so no square ever lingers underneath the cursor at the end of the animation.
#[allow(clippy::too_many_arguments)]
pub fn render_kitty_quad_into_u32(
    dst: &mut [u32],
    stride: usize,
    width: usize,
    height: usize,
    x: [f32; 4],
    y: [f32; 4],
    cursor_mask: Option<([f32; 2], [f32; 2])>,
    rgb: u32,
    opacity: u8,
    mut dirty_rows: Option<&mut Vec<(usize, usize)>>,
) {
    if width == 0 || height == 0 || opacity == 0 {
        return;
    }

    let r_c = ((rgb >> 16) & 0xFF) as f32;
    let g_c = ((rgb >> 8) & 0xFF) as f32;
    let b_c = (rgb & 0xFF) as f32;
    let base_alpha = opacity as f32 / 255.0;
    let solid_px = pack_premul_bgra(r_c, g_c, b_c, base_alpha);

    let edges = [
        (x[0], y[0], x[1], y[1]),
        (x[1], y[1], x[2], y[2]),
        (x[2], y[2], x[3], y[3]),
        (x[3], y[3], x[0], y[0]),
    ];

    let mut cross_pos = true;
    let mut cross_neg = true;
    for i in 0..4 {
        let e0 = edges[i];
        let e1 = edges[(i + 1) % 4];
        let c = (e0.2 - e0.0) * (e1.3 - e1.1) - (e0.3 - e0.1) * (e1.2 - e1.0);
        if c < -1e-4 {
            cross_pos = false;
        }
        if c > 1e-4 {
            cross_neg = false;
        }
    }

    if cross_pos || cross_neg {
        let sign = if cross_pos { 1.0f32 } else { -1.0f32 };
        let mut nx = [0.0f32; 4];
        let mut ny = [0.0f32; 4];
        let mut c0 = [0.0f32; 4];
        for i in 0..4 {
            let (x0, y0, x1, y1) = edges[i];
            let ex = x1 - x0;
            let ey = y1 - y0;
            let len = ex.hypot(ey).max(1e-6);
            nx[i] = (-ey * sign) / len;
            ny[i] = (ex * sign) / len;
            c0[i] = -(x0 * nx[i] + y0 * ny[i]);
        }

        let min_y = y
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min)
            .floor()
            .max(0.0) as usize;
        let max_y = (y
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil() as usize
            + 1)
            .min(height);

        for row in min_y..max_y {
            let py = row as f32 + 0.5;
            // Solve linear inequalities `x * nx[i] + (py * ny[i] + c0[i]) >= -0.5` (outer)
            // and `>= +0.5` (solid interior) directly in O(4) per row!
            let mut out_l = 0.0f32;
            let mut out_r = width as f32;
            let mut in_l = 0.0f32;
            let mut in_r = width as f32;
            let mut row_empty = false;

            for i in 0..4 {
                let rhs = py * ny[i] + c0[i];
                let a = nx[i];
                if a.abs() < 1e-6 {
                    if rhs < -0.5 {
                        row_empty = true;
                        break;
                    }
                    if rhs < 0.5 {
                        // Horizontal edge lies inside AA band for this entire row -> no solid fill.
                        in_l = width as f32;
                        in_r = 0.0;
                    }
                } else if a > 0.0 {
                    out_l = out_l.max((-0.5 - rhs) / a);
                    in_l = in_l.max((0.5 - rhs) / a);
                } else {
                    out_r = out_r.min((-0.5 - rhs) / a);
                    in_r = in_r.min((0.5 - rhs) / a);
                }
            }

            if row_empty || out_l >= out_r {
                continue;
            }

            let x0 = (out_l - 0.5).floor().max(0.0) as usize;
            let x1 = ((out_r + 0.5).ceil() as usize).min(width);
            if x0 >= x1 {
                continue;
            }

            let solid0 = ((in_l + 0.5).ceil().max(x0 as f32) as usize).min(x1);
            let solid1 = ((in_r - 0.5).floor().max(solid0 as f32) as usize).min(x1);

            let row_off = row * stride;
            let row_slice = &mut dst[row_off..row_off + width];

            // Fast SIMD-friendly fill for the solid interior!
            if solid0 < solid1 {
                row_slice[solid0..solid1].fill(solid_px);
            }

            // Analytical 1px AA only for the narrow left/right edge fringes.
            let mut d = [0.0f32; 4];
            let mut eval_range = |start: usize, end: usize, row_slice: &mut [u32]| {
                if start >= end {
                    return;
                }
                let px0 = start as f32 + 0.5;
                for i in 0..4 {
                    d[i] = px0 * nx[i] + py * ny[i] + c0[i];
                }
                for px in row_slice.iter_mut().take(end).skip(start) {
                    let min_in = d[0].min(d[1]).min(d[2]).min(d[3]);
                    let cov = (min_in + 0.5).clamp(0.0, 1.0) * base_alpha;
                    if cov > 0.0 {
                        *px = pack_premul_bgra(r_c, g_c, b_c, cov);
                    }
                    for i in 0..4 {
                        d[i] += nx[i];
                    }
                }
            };

            if solid0 < solid1 {
                eval_range(x0, solid0, row_slice);
                eval_range(solid1, x1, row_slice);
            } else {
                eval_range(x0, x1, row_slice);
            }

            if let Some(ref mut dr) = dirty_rows {
                if row < dr.len() {
                    dr[row] = (x0, x1);
                }
            }
        }
        apply_cursor_mask(dst, stride, width, height, cursor_mask);
        return;
    }

    // Concave/twisted fallback during sharp mid-flight reversal: union of triangles (0,1,2) & (0,2,3).
    let tris = [
        [(x[0], y[0]), (x[1], y[1]), (x[2], y[2])],
        [(x[0], y[0]), (x[2], y[2]), (x[3], y[3])],
    ];
    for tri in tris {
        rasterize_triangle_u32(
            dst,
            stride,
            width,
            height,
            tri,
            r_c,
            g_c,
            b_c,
            base_alpha,
            dirty_rows.as_deref_mut(),
        );
    }
    apply_cursor_mask(dst, stride, width, height, cursor_mask);
}

/// Zeroes pixels inside the destination cursor bounding box (exact equivalent of Kitty's
/// `opacity *= 1.0 - (in_x * in_y)` in `kitty/shaders/trail.slang`), eliminating any lingering
/// block underneath the mouse cursor as the trail collapses.
fn apply_cursor_mask(
    dst: &mut [u32],
    stride: usize,
    width: usize,
    height: usize,
    cursor_mask: Option<([f32; 2], [f32; 2])>,
) {
    let Some(([mx0, mx1], [my0, my1])) = cursor_mask else {
        return;
    };
    let y0 = (my0.floor().max(0.0) as usize).min(height);
    let y1 = (my1.ceil().max(0.0) as usize).min(height);
    let x0 = (mx0.floor().max(0.0) as usize).min(width);
    let x1 = (mx1.ceil().max(0.0) as usize).min(width);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for row in y0..y1 {
        let off = row * stride;
        dst[off + x0..off + x1].fill(0);
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_triangle_u32(
    dst: &mut [u32],
    stride: usize,
    width: usize,
    height: usize,
    tri: [(f32, f32); 3],
    r_c: f32,
    g_c: f32,
    b_c: f32,
    base_alpha: f32,
    mut dirty_rows: Option<&mut Vec<(usize, usize)>>,
) {
    let area = (tri[1].0 - tri[0].0) * (tri[2].1 - tri[0].1)
        - (tri[1].1 - tri[0].1) * (tri[2].0 - tri[0].0);
    if area.abs() < 1e-4 {
        return;
    }
    let sign = if area > 0.0 { 1.0f32 } else { -1.0f32 };
    let mut nx = [0.0f32; 3];
    let mut ny = [0.0f32; 3];
    let mut c0 = [0.0f32; 3];
    for i in 0..3 {
        let p0 = tri[i];
        let p1 = tri[(i + 1) % 3];
        let ex = p1.0 - p0.0;
        let ey = p1.1 - p0.1;
        let len = ex.hypot(ey).max(1e-6);
        nx[i] = (-ey * sign) / len;
        ny[i] = (ex * sign) / len;
        c0[i] = -(p0.0 * nx[i] + p0.1 * ny[i]);
    }

    let min_x = tri
        .iter()
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0) as usize;
    let max_x = (tri
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as usize
        + 1)
        .min(width);
    let min_y = tri
        .iter()
        .map(|p| p.1)
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0) as usize;
    let max_y = (tri
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as usize
        + 1)
        .min(height);

    for row in min_y..max_y {
        let py = row as f32 + 0.5;
        let row_off = row * stride;
        let mut wrote_any = false;
        let mut d = [
            (min_x as f32 + 0.5) * nx[0] + py * ny[0] + c0[0],
            (min_x as f32 + 0.5) * nx[1] + py * ny[1] + c0[1],
            (min_x as f32 + 0.5) * nx[2] + py * ny[2] + c0[2],
        ];
        for col in min_x..max_x {
            let min_in = d[0].min(d[1]).min(d[2]);
            let cov = (min_in + 0.5).clamp(0.0, 1.0) * base_alpha;
            if cov > 0.0 {
                let px = pack_premul_bgra(r_c, g_c, b_c, cov);
                if (px >> 24) > (dst[row_off + col] >> 24) {
                    dst[row_off + col] = px;
                    wrote_any = true;
                }
            }
            for i in 0..3 {
                d[i] += nx[i];
            }
        }
        if wrote_any {
            if let Some(ref mut dr) = dirty_rows {
                if row < dr.len() {
                    let (old0, old1) = dr[row];
                    dr[row] = if old1 == 0 {
                        (min_x, max_x)
                    } else {
                        (old0.min(min_x), old1.max(max_x))
                    };
                }
            }
        }
    }
}
