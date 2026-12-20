use aerospace_core::model::{MonitorInfo, Rect};
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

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
    monitors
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
