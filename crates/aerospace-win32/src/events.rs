use crate::windows_api::id_from_hwnd;
use aerospace_core::model::WindowId;
use std::sync::{mpsc::Sender, OnceLock, RwLock};
use std::thread;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, MSG,
    OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

#[derive(Debug, Clone)]
pub enum WinEvent {
    Created(WindowId),
    Destroyed(WindowId),
    Shown(WindowId),
    Hidden(WindowId),
    ForegroundChanged(WindowId),
    MinimizeStart(WindowId),
    MinimizeEnd(WindowId),
    MoveSizeEnd(WindowId),
    TitleChanged(WindowId),
}

static EVENT_TX: OnceLock<RwLock<Option<Sender<WinEvent>>>> = OnceLock::new();

fn event_tx() -> &'static RwLock<Option<Sender<WinEvent>>> {
    EVENT_TX.get_or_init(|| RwLock::new(None))
}

pub fn start_win_event_thread(tx: Sender<WinEvent>) -> thread::JoinHandle<()> {
    if let Ok(mut guard) = event_tx().write() {
        *guard = Some(tx);
    }

    thread::spawn(|| unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hooks = [
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            ),
            SetWinEventHook(
                EVENT_SYSTEM_MOVESIZEEND,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            ),
            SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            ),
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_HIDE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            ),
            SetWinEventHook(
                EVENT_OBJECT_NAMECHANGE,
                EVENT_OBJECT_NAMECHANGE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            ),
        ];

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        for h in hooks {
            if !h.is_invalid() {
                let _ = UnhookWinEvent(h);
            }
        }
    })
}

unsafe extern "system" fn win_event_proc(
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
    let ev = match event {
        EVENT_OBJECT_CREATE => WinEvent::Created(wid),
        EVENT_OBJECT_DESTROY => WinEvent::Destroyed(wid),
        EVENT_OBJECT_SHOW => WinEvent::Shown(wid),
        EVENT_OBJECT_HIDE => WinEvent::Hidden(wid),
        EVENT_SYSTEM_FOREGROUND => WinEvent::ForegroundChanged(wid),
        EVENT_SYSTEM_MINIMIZESTART => WinEvent::MinimizeStart(wid),
        EVENT_SYSTEM_MINIMIZEEND => WinEvent::MinimizeEnd(wid),
        EVENT_SYSTEM_MOVESIZEEND => WinEvent::MoveSizeEnd(wid),
        EVENT_OBJECT_NAMECHANGE => WinEvent::TitleChanged(wid),
        _ => return,
    };
    if let Ok(guard) = event_tx().read() {
        if let Some(ref tx) = *guard {
            let _ = tx.send(ev);
        }
    }
}
