use aerospace_core::model::WindowId;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{mpsc::Sender, OnceLock, RwLock};
use std::thread;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CENTER, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BOLD, HDC,
    OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    LoadIconW, PostMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, HICON, HMENU, ICONINFO, IDI_APPLICATION,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SPI_SETWORKAREA,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WINDOW_EX_STYLE, WM_APP, WM_COMMAND, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_RBUTTONUP, WM_SETTINGCHANGE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_UPDATE_TRAY: u32 = WM_APP + 2;

const MENU_ID_RELOAD: usize = 1001;
const MENU_ID_TOGGLE: usize = 1002;
const MENU_ID_QUIT: usize = 1003;
const MENU_ID_DYNAMIC_BASE: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayWindowEntry {
    pub id: WindowId,
    pub app_name: String,
    pub title: String,
    pub is_focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayWorkspaceEntry {
    pub name: String,
    pub is_focused: bool,
    pub is_visible: bool,
    pub windows: Vec<TrayWindowEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySnapshot {
    pub focused_workspace: String,
    pub active_mode: String,
    pub enabled: bool,
    pub workspaces: Vec<TrayWorkspaceEntry>,
}

impl Default for TraySnapshot {
    fn default() -> Self {
        Self {
            focused_workspace: "1".to_string(),
            active_mode: "main".to_string(),
            enabled: true,
            workspaces: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TrayAction {
    ReloadConfig,
    ToggleEnable,
    Quit,
    DisplayChanged,
    SwitchWorkspace(String),
    FocusWindow(WindowId),
}

struct TrayShared {
    tx: Option<Sender<TrayAction>>,
    hwnd: isize,
    snapshot: TraySnapshot,
    dynamic_actions: Vec<TrayAction>,
    taskbar_created_msg: u32,
    current_icon: isize,
    last_icon_key: (String, String, bool),
}

static TRAY_SHARED: OnceLock<RwLock<TrayShared>> = OnceLock::new();

fn tray_shared() -> &'static RwLock<TrayShared> {
    TRAY_SHARED.get_or_init(|| {
        RwLock::new(TrayShared {
            tx: None,
            hwnd: 0,
            snapshot: TraySnapshot::default(),
            dynamic_actions: Vec::new(),
            taskbar_created_msg: 0,
            current_icon: 0,
            last_icon_key: (String::new(), String::new(), true),
        })
    })
}

pub fn update_tray_snapshot(snapshot: TraySnapshot) {
    let hwnd_raw = if let Ok(mut guard) = tray_shared().write() {
        if guard.snapshot == snapshot {
            return;
        }
        guard.snapshot = snapshot;
        guard.hwnd
    } else {
        0
    };
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut c_void),
                WM_UPDATE_TRAY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn update_tray_tooltip(mode: &str, enabled: bool) {
    let hwnd_raw = if let Ok(mut guard) = tray_shared().write() {
        guard.snapshot.active_mode = mode.to_string();
        guard.snapshot.enabled = enabled;
        guard.hwnd
    } else {
        0
    };
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut c_void),
                WM_UPDATE_TRAY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn start_tray_thread(tx: Sender<TrayAction>) -> thread::JoinHandle<()> {
    if let Ok(mut guard) = tray_shared().write() {
        guard.tx = Some(tx);
    }

    thread::spawn(|| unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("AeroSpaceWinTrayWindow");

        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("AeroSpaceWinTray"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        );
        let Ok(hwnd) = hwnd else {
            tracing::error!("Failed to create tray message window");
            return;
        };

        if let Ok(mut guard) = tray_shared().write() {
            guard.hwnd = hwnd.0 as isize;
            guard.taskbar_created_msg = taskbar_created;
        }

        add_or_update_tray_icon(hwnd, true);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        if let Ok(mut guard) = tray_shared().write() {
            if guard.current_icon != 0 {
                let _ = DestroyIcon(HICON(guard.current_icon as *mut c_void));
                guard.current_icon = 0;
            }
        }
        let _ = DestroyWindow(hwnd);
    })
}

unsafe fn add_or_update_tray_icon(hwnd: HWND, add: bool) {
    let (ws, mode, enabled, prev_icon, needs_new_icon) = match tray_shared().read() {
        Ok(g) => {
            let key = (
                g.snapshot.focused_workspace.clone(),
                g.snapshot.active_mode.clone(),
                g.snapshot.enabled,
            );
            let needs = add || g.current_icon == 0 || g.last_icon_key != key;
            (key.0, key.1, key.2, g.current_icon, needs)
        }
        Err(_) => return,
    };

    let icon = if needs_new_icon {
        let new_icon = create_workspace_badge_icon(&ws, &mode, enabled)
            .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        if let Ok(mut g) = tray_shared().write() {
            let old = g.current_icon;
            g.current_icon = new_icon.0 as isize;
            g.last_icon_key = (ws.clone(), mode.clone(), enabled);
            if old != 0 && old != new_icon.0 as isize {
                let _ = DestroyIcon(HICON(old as *mut c_void));
            }
        }
        new_icon
    } else {
        HICON(prev_icon as *mut c_void)
    };

    let tip = if enabled {
        format!("AeroSpace · Workspace {ws} [{mode}]")
    } else {
        format!("AeroSpace · Workspace {ws} [disabled]")
    };

    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon,
        ..Default::default()
    };
    let wide: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (i, ch) in wide.into_iter().enumerate() {
        nid.szTip[i] = ch;
    }

    let op = if add { NIM_ADD } else { NIM_MODIFY };
    let _ = Shell_NotifyIconW(op, &nid);
}

/// Reads Windows taskbar light/dark theme (`SystemUsesLightTheme`: 1 = light, 0 = dark).
unsafe fn is_taskbar_light_theme() -> bool {
    let mut val: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = RegGetValueW(
        HKEY_CURRENT_USER,
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("SystemUsesLightTheme"),
        RRF_RT_REG_DWORD,
        None,
        Some(&mut val as *mut u32 as *mut c_void),
        Some(&mut size),
    );
    status.is_ok() && val != 0
}

/// Renders a clean, borderless workspace label tray icon (`HICON`) on a transparent background
/// (matching macOS AeroSpace's menu bar workspace indicator).
unsafe fn create_workspace_badge_icon(workspace: &str, mode: &str, enabled: bool) -> Option<HICON> {
    let icon_px = GetSystemMetrics(SM_CXSMICON).clamp(24, 64) as usize;
    let size = icon_px.max(32);

    let light_taskbar = is_taskbar_light_theme();
    let text_rgb = if !enabled {
        0x8A929Eu32
    } else if mode != "main" {
        if light_taskbar { 0xB45309u32 } else { 0xF5C27Bu32 }
    } else if light_taskbar {
        0x1E293Bu32
    } else {
        0xF1F5F9u32
    };

    let label: String = workspace.chars().take(3).collect();
    let label = if label.is_empty() {
        "?".to_string()
    } else {
        label
    };
    let text_mask = render_text_alpha_mask(size, &label)?;
    let bgra = render_text_icon_bgra(&text_mask, text_rgb);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut color_bits: *mut c_void = std::ptr::null_mut();
    let Ok(hbm_color) =
        CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut color_bits, None, 0)
    else {
        return None;
    };
    if color_bits.is_null() {
        let _ = DeleteObject(hbm_color);
        return None;
    }
    std::ptr::copy_nonoverlapping(bgra.as_ptr(), color_bits as *mut u8, bgra.len());

    let hbm_mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
    let icon_info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let icon = CreateIconIndirect(&icon_info).ok();

    let _ = DeleteObject(hbm_color);
    let _ = DeleteObject(hbm_mask);
    icon
}

/// Converts a single-channel anti-aliased glyph alpha mask into a premultiplied BGRA buffer
/// with a completely transparent background (no box or border).
pub fn render_text_icon_bgra(alpha_mask: &[u8], text_rgb: u32) -> Vec<u8> {
    let r = ((text_rgb >> 16) & 0xFF) as f32;
    let g = ((text_rgb >> 8) & 0xFF) as f32;
    let b = (text_rgb & 0xFF) as f32;
    let mut buf = vec![0u8; alpha_mask.len() * 4];
    for (i, &a) in alpha_mask.iter().enumerate() {
        if a > 0 {
            let cov = a as f32 / 255.0;
            let idx = i * 4;
            buf[idx] = (b * cov).round() as u8;
            buf[idx + 1] = (g * cov).round() as u8;
            buf[idx + 2] = (r * cov).round() as u8;
            buf[idx + 3] = a;
        }
    }
    buf
}

unsafe fn render_text_alpha_mask(size: usize, text: &str) -> Option<Vec<u8>> {
    let dc = CreateCompatibleDC(HDC::default());
    if dc.is_invalid() {
        return None;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(hbmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(dc);
        return None;
    };
    if bits.is_null() {
        let _ = DeleteObject(hbmp);
        let _ = DeleteDC(dc);
        return None;
    }
    std::ptr::write_bytes(bits as *mut u8, 0, size * size * 4);

    let old_bmp = SelectObject(dc, hbmp);
    let font_scale = match text.chars().count() {
        1 => 0.88,
        2 => 0.68,
        _ => 0.52,
    };
    let font_height = -((size as f32 * font_scale).round() as i32);
    let hfont = CreateFontW(
        font_height,
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        ANTIALIASED_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        w!("Segoe UI"),
    );
    let old_font = SelectObject(dc, hfont);
    let _ = SetBkMode(dc, TRANSPARENT);
    let _ = SetTextColor(dc, COLORREF(0x00FFFFFF));

    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: size as i32,
        bottom: size as i32,
    };
    let _ = DrawTextW(
        dc,
        &mut wide,
        &mut rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
    );

    let raw = std::slice::from_raw_parts(bits as *const u8, size * size * 4);
    let mut alpha = vec![0u8; size * size];
    for i in 0..(size * size) {
        // Max of R/G/B gives clean anti-aliased glyph coverage.
        alpha[i] = raw[i * 4].max(raw[i * 4 + 1]).max(raw[i * 4 + 2]);
    }

    SelectObject(dc, old_font);
    SelectObject(dc, old_bmp);
    let _ = DeleteObject(hfont);
    let _ = DeleteObject(hbmp);
    let _ = DeleteDC(dc);
    Some(alpha)
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = tray_shared()
        .read()
        .map(|g| g.taskbar_created_msg)
        .unwrap_or(0);
    if taskbar_created != 0 && msg == taskbar_created {
        add_or_update_tray_icon(hwnd, true);
        send_action(TrayAction::DisplayChanged);
        return LRESULT(0);
    }

    match msg {
        WM_DISPLAYCHANGE => {
            send_action(TrayAction::DisplayChanged);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if wparam.0 == SPI_SETWORKAREA.0 as usize {
                send_action(TrayAction::DisplayChanged);
            }
            LRESULT(0)
        }
        WM_UPDATE_TRAY => {
            add_or_update_tray_icon(hwnd, false);
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                MENU_ID_RELOAD => send_action(TrayAction::ReloadConfig),
                MENU_ID_TOGGLE => send_action(TrayAction::ToggleEnable),
                MENU_ID_QUIT => send_action(TrayAction::Quit),
                other if other >= MENU_ID_DYNAMIC_BASE => {
                    let idx = other - MENU_ID_DYNAMIC_BASE;
                    let act = tray_shared()
                        .read()
                        .ok()
                        .and_then(|g| g.dynamic_actions.get(idx).cloned());
                    if let Some(a) = act {
                        send_action(a);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn to_wide_z(s: &str) -> Vec<u16> {
    // Escape '&' as '&&' so Windows menu mnemonics don't underline random characters.
    let escaped = s.replace('&', "&&");
    escaped.encode_utf16().chain(std::iter::once(0)).collect()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let snapshot = match tray_shared().read() {
        Ok(g) => g.snapshot.clone(),
        Err(_) => return,
    };

    let Ok(menu): Result<HMENU, _> = CreatePopupMenu() else {
        return;
    };
    let mut dynamic_actions: Vec<TrayAction> = Vec::new();
    let mut empty_submenu: Option<HMENU> = None;

    // Header line.
    let header = if snapshot.enabled {
        format!(
            "AeroSpace · Workspace {} [{}]",
            snapshot.focused_workspace, snapshot.active_mode
        )
    } else {
        format!(
            "AeroSpace · Workspace {} [disabled]",
            snapshot.focused_workspace
        )
    };
    let header_w = to_wide_z(&header);
    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(header_w.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    // Show all non-empty or visible/focused workspaces inline with their apps/windows.
    let mut empty_workspaces: Vec<&TrayWorkspaceEntry> = Vec::new();
    for ws in &snapshot.workspaces {
        if ws.windows.is_empty() && !ws.is_focused && !ws.is_visible {
            empty_workspaces.push(ws);
            continue;
        }
        let ws_id = MENU_ID_DYNAMIC_BASE + dynamic_actions.len();
        dynamic_actions.push(TrayAction::SwitchWorkspace(ws.name.clone()));

        let ws_label = if ws.is_focused {
            format!("Workspace {} (focused)", ws.name)
        } else if ws.is_visible {
            format!("Workspace {} (visible)", ws.name)
        } else {
            format!("Workspace {}", ws.name)
        };
        let ws_w = to_wide_z(&ws_label);
        let flags = if ws.is_focused {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(menu, flags, ws_id, PCWSTR(ws_w.as_ptr()));

        for win in &ws.windows {
            let win_id = MENU_ID_DYNAMIC_BASE + dynamic_actions.len();
            dynamic_actions.push(TrayAction::FocusWindow(win.id));

            let prefix = if win.is_focused { "    * " } else { "      " };
            let label = if win.title.is_empty() {
                format!("{prefix}{}", win.app_name)
            } else {
                format!(
                    "{prefix}{} - {}",
                    win.app_name,
                    truncate_chars(&win.title, 42)
                )
            };
            let win_w = to_wide_z(&label);
            let _ = AppendMenuW(menu, MF_STRING, win_id, PCWSTR(win_w.as_ptr()));
        }
    }

    // Group remaining empty persistent workspaces inside a clean submenu.
    if !empty_workspaces.is_empty() {
        if let Ok(sub) = CreatePopupMenu() {
            for ws in empty_workspaces {
                let ws_id = MENU_ID_DYNAMIC_BASE + dynamic_actions.len();
                dynamic_actions.push(TrayAction::SwitchWorkspace(ws.name.clone()));
                let label = format!("Workspace {}", ws.name);
                let w_str = to_wide_z(&label);
                let _ = AppendMenuW(sub, MF_STRING, ws_id, PCWSTR(w_str.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let sub_label = to_wide_z("Empty workspaces");
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(sub_label.as_ptr()));
            empty_submenu = Some(sub);
        }
    }

    if let Ok(mut g) = tray_shared().write() {
        g.dynamic_actions = dynamic_actions;
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, MENU_ID_RELOAD, w!("Reload config"));
    let toggle_label = if snapshot.enabled {
        w!("Disable AeroSpace")
    } else {
        w!("Enable AeroSpace")
    };
    let _ = AppendMenuW(menu, MF_STRING, MENU_ID_TOGGLE, toggle_label);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, MENU_ID_QUIT, w!("Quit AeroSpace"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    if let Some(sub) = empty_submenu {
        let _ = DestroyMenu(sub);
    }
    let _ = DestroyMenu(menu);
}

fn send_action(action: TrayAction) {
    if let Ok(guard) = tray_shared().read() {
        if let Some(ref tx) = guard.tx {
            let _ = tx.send(action);
        }
    }
}
