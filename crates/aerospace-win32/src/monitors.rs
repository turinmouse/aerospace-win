use aerospace_core::model::{MonitorInfo, Rect};
use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowRect, IsWindowVisible, MONITORINFOF_PRIMARY,
};

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorInfo>;
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(monitor_enum_proc), LPARAM(ptr as isize));
    }

    monitors.sort_by(|a, b| {
        a.rect
            .min_x()
            .partial_cmp(&b.rect.min_x())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.rect
                    .min_y()
                    .partial_cmp(&b.rect.min_y())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    for (idx, m) in monitors.iter_mut().enumerate() {
        m.id = idx + 1;
    }

    if !is_taskbar_auto_hide() {
        let taskbars = enumerate_visible_taskbar_rects();
        for m in &mut monitors {
            for &bar in &taskbars {
                m.visible_rect = subtract_docked_bar(m.rect, m.visible_rect, bar);
            }
        }
    }

    monitors
}

/// Subtracts a docked taskbar rect from `work_rect` when it sits flush against an edge of
/// `mon_rect` (e.g. a secondary top taskbar whose bounds were not yet reflected in `rcWork`).
pub fn subtract_docked_bar(mon_rect: Rect, work_rect: Rect, bar_rect: Rect) -> Rect {
    let eps = 2.0;
    if bar_rect.width < 1.0 || bar_rect.height < 1.0 {
        return work_rect;
    }
    let inside_x =
        bar_rect.min_x() >= mon_rect.min_x() - eps && bar_rect.max_x() <= mon_rect.max_x() + eps;
    let inside_y =
        bar_rect.min_y() >= mon_rect.min_y() - eps && bar_rect.max_y() <= mon_rect.max_y() + eps;
    if !inside_x || !inside_y {
        return work_rect;
    }

    let mut left = work_rect.min_x();
    let mut top = work_rect.min_y();
    let mut right = work_rect.max_x();
    let mut bottom = work_rect.max_y();

    let spans_width = bar_rect.width >= mon_rect.width * 0.8 && bar_rect.height <= mon_rect.height * 0.25;
    let spans_height = bar_rect.height >= mon_rect.height * 0.8 && bar_rect.width <= mon_rect.width * 0.25;

    if spans_width {
        if (bar_rect.min_y() - mon_rect.min_y()).abs() <= eps {
            top = top.max(bar_rect.max_y());
        } else if (bar_rect.max_y() - mon_rect.max_y()).abs() <= eps {
            bottom = bottom.min(bar_rect.min_y());
        }
    } else if spans_height {
        if (bar_rect.min_x() - mon_rect.min_x()).abs() <= eps {
            left = left.max(bar_rect.max_x());
        } else if (bar_rect.max_x() - mon_rect.max_x()).abs() <= eps {
            right = right.min(bar_rect.min_x());
        }
    }

    if right - left >= 1.0 && bottom - top >= 1.0 {
        Rect::new(left, top, right - left, bottom - top)
    } else {
        work_rect
    }
}

fn is_taskbar_auto_hide() -> bool {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        (state & (ABS_AUTOHIDE as usize)) != 0
    }
}

pub fn enumerate_visible_taskbars() -> Vec<(isize, Rect)> {
    let mut bars = Vec::new();
    let classes = [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")];
    unsafe {
        for class_name in classes {
            let mut cur = HWND::default();
            loop {
                let Ok(found) = FindWindowExW(HWND::default(), cur, class_name, PCWSTR::null())
                else {
                    break;
                };
                if found.0.is_null() {
                    break;
                }
                cur = found;
                if IsWindowVisible(found).as_bool() {
                    let mut r = RECT::default();
                    if GetWindowRect(found, &mut r).is_ok() {
                        bars.push((
                            found.0 as isize,
                            Rect::new(
                                r.left as f64,
                                r.top as f64,
                                (r.right - r.left) as f64,
                                (r.bottom - r.top) as f64,
                            ),
                        ));
                    }
                }
            }
        }
    }
    bars
}

pub fn enumerate_visible_taskbar_rects() -> Vec<Rect> {
    enumerate_visible_taskbars()
        .into_iter()
        .map(|(_, r)| r)
        .collect()
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _).as_bool() {
        let rc = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        let is_main = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

        let device_name = utf16_z_to_string(&info.szDevice);
        let friendly_name = query_monitor_friendly_name(&info.szDevice).unwrap_or(device_name);

        list.push(MonitorInfo {
            id: 0,
            name: friendly_name,
            rect: Rect::new(
                rc.left as f64,
                rc.top as f64,
                (rc.right - rc.left) as f64,
                (rc.bottom - rc.top) as f64,
            ),
            visible_rect: Rect::new(
                work.left as f64,
                work.top as f64,
                (work.right - work.left) as f64,
                (work.bottom - work.top) as f64,
            ),
            is_main,
        });
    }
    BOOL(1)
}

unsafe fn query_monitor_friendly_name(device: &[u16; 32]) -> Option<String> {
    let mut dd = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    if EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut dd, 0).as_bool() {
        let s = utf16_z_to_string(&dd.DeviceString);
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn utf16_z_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
