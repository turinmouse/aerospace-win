use aerospace_core::config::Config;
use aerospace_core::keys::{KeyCode, Modifiers, PhysicalHotkey};
use std::collections::HashMap;
use std::sync::{mpsc::Sender, OnceLock, RwLock};
use std::thread;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_0, VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8, VK_9, VK_A, VK_ADD,
    VK_B, VK_BACK, VK_C, VK_CLEAR, VK_CONTROL, VK_D, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN,
    VK_E, VK_END, VK_ESCAPE, VK_F, VK_F1, VK_F10, VK_F11, VK_F12, VK_F13, VK_F14, VK_F15, VK_F16,
    VK_F17, VK_F18, VK_F19, VK_F2, VK_F20, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_G,
    VK_H, VK_HOME, VK_I, VK_J, VK_K, VK_L, VK_LEFT, VK_LWIN, VK_M, VK_MENU, VK_MULTIPLY, VK_N,
    VK_NEXT, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6,
    VK_NUMPAD7, VK_NUMPAD8, VK_NUMPAD9, VK_O, VK_OEM_1, VK_OEM_102, VK_OEM_2, VK_OEM_3, VK_OEM_4,
    VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_P,
    VK_PRIOR, VK_Q, VK_R, VK_RETURN, VK_RIGHT, VK_RWIN, VK_S, VK_SHIFT, VK_SPACE, VK_SUBTRACT,
    VK_T, VK_TAB, VK_U, VK_UP, VK_V, VK_W, VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_SYSKEYDOWN,
};

#[derive(Debug, Clone)]
pub struct HotkeyEvent {
    pub mode: String,
    pub binding_code: String,
}

#[derive(Default)]
struct SharedHookState {
    enabled: bool,
    active_mode: String,
    /// Map: mode_name -> (PhysicalHotkey -> description_with_key_code)
    mode_bindings: HashMap<String, HashMap<PhysicalHotkey, String>>,
    tx: Option<Sender<HotkeyEvent>>,
}

static HOOK_STATE: OnceLock<RwLock<SharedHookState>> = OnceLock::new();

fn hook_state() -> &'static RwLock<SharedHookState> {
    HOOK_STATE.get_or_init(|| RwLock::new(SharedHookState::default()))
}

pub fn update_hotkey_table(config: &Config, active_mode: &str, enabled: bool) {
    let mut table: HashMap<String, HashMap<PhysicalHotkey, String>> = HashMap::new();
    for (mode_name, mode) in &config.modes {
        let mut inner = HashMap::new();
        for b in mode.bindings.values() {
            inner.insert(b.hotkey.clone(), b.description_with_key_code.clone());
        }
        table.insert(mode_name.clone(), inner);
    }
    if let Ok(mut guard) = hook_state().write() {
        guard.enabled = enabled;
        guard.active_mode = active_mode.to_string();
        guard.mode_bindings = table;
    }
}

pub fn start_keyboard_hook_thread(tx: Sender<HotkeyEvent>) -> thread::JoinHandle<()> {
    if let Ok(mut guard) = hook_state().write() {
        guard.tx = Some(tx);
    }

    thread::spawn(|| unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0);
        let Ok(hook) = hook else {
            tracing::error!("Failed to install WH_KEYBOARD_LL hook");
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    })
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN) {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if (kb.flags.0 & LLKHF_INJECTED.0) == 0 {
            let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
            if let Some(key_code) = vk_to_keycode(kb.vkCode as u16, extended) {
                let modifiers = current_modifiers();
                let physical = PhysicalHotkey {
                    modifiers,
                    key_code,
                };
                if let Ok(guard) = hook_state().read() {
                    if guard.enabled {
                        if let Some(bindings) = guard.mode_bindings.get(&guard.active_mode) {
                            if let Some(desc) = bindings.get(&physical) {
                                if let Some(ref tx) = guard.tx {
                                    let _ = tx.send(HotkeyEvent {
                                        mode: guard.active_mode.clone(),
                                        binding_code: desc.clone(),
                                    });
                                }
                                return LRESULT(1);
                            }
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe fn current_modifiers() -> Modifiers {
    let is_down = |vk: u16| (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0;
    Modifiers {
        alt: is_down(VK_MENU.0),
        ctrl: is_down(VK_CONTROL.0),
        cmd: is_down(VK_LWIN.0) || is_down(VK_RWIN.0),
        shift: is_down(VK_SHIFT.0),
    }
}

pub fn vk_to_keycode(vk: u16, extended: bool) -> Option<KeyCode> {
    Some(match vk {
        x if x == VK_A.0 => KeyCode::A,
        x if x == VK_B.0 => KeyCode::B,
        x if x == VK_C.0 => KeyCode::C,
        x if x == VK_D.0 => KeyCode::D,
        x if x == VK_E.0 => KeyCode::E,
        x if x == VK_F.0 => KeyCode::F,
        x if x == VK_G.0 => KeyCode::G,
        x if x == VK_H.0 => KeyCode::H,
        x if x == VK_I.0 => KeyCode::I,
        x if x == VK_J.0 => KeyCode::J,
        x if x == VK_K.0 => KeyCode::K,
        x if x == VK_L.0 => KeyCode::L,
        x if x == VK_M.0 => KeyCode::M,
        x if x == VK_N.0 => KeyCode::N,
        x if x == VK_O.0 => KeyCode::O,
        x if x == VK_P.0 => KeyCode::P,
        x if x == VK_Q.0 => KeyCode::Q,
        x if x == VK_R.0 => KeyCode::R,
        x if x == VK_S.0 => KeyCode::S,
        x if x == VK_T.0 => KeyCode::T,
        x if x == VK_U.0 => KeyCode::U,
        x if x == VK_V.0 => KeyCode::V,
        x if x == VK_W.0 => KeyCode::W,
        x if x == VK_X.0 => KeyCode::X,
        x if x == VK_Y.0 => KeyCode::Y,
        x if x == VK_Z.0 => KeyCode::Z,
        x if x == VK_0.0 => KeyCode::Num0,
        x if x == VK_1.0 => KeyCode::Num1,
        x if x == VK_2.0 => KeyCode::Num2,
        x if x == VK_3.0 => KeyCode::Num3,
        x if x == VK_4.0 => KeyCode::Num4,
        x if x == VK_5.0 => KeyCode::Num5,
        x if x == VK_6.0 => KeyCode::Num6,
        x if x == VK_7.0 => KeyCode::Num7,
        x if x == VK_8.0 => KeyCode::Num8,
        x if x == VK_9.0 => KeyCode::Num9,
        x if x == VK_OEM_MINUS.0 => KeyCode::Minus,
        x if x == VK_OEM_PLUS.0 => KeyCode::Equal,
        x if x == VK_OEM_4.0 => KeyCode::LeftSquareBracket,
        x if x == VK_OEM_6.0 => KeyCode::RightSquareBracket,
        x if x == VK_OEM_5.0 => KeyCode::Backslash,
        x if x == VK_OEM_1.0 => KeyCode::Semicolon,
        x if x == VK_OEM_7.0 => KeyCode::Quote,
        x if x == VK_OEM_COMMA.0 => KeyCode::Comma,
        x if x == VK_OEM_PERIOD.0 => KeyCode::Period,
        x if x == VK_OEM_2.0 => KeyCode::Slash,
        x if x == VK_OEM_3.0 => KeyCode::Backtick,
        x if x == VK_OEM_102.0 => KeyCode::SectionSign,
        x if x == VK_SPACE.0 => KeyCode::Space,
        x if x == VK_RETURN.0 && extended => KeyCode::KeypadEnter,
        x if x == VK_RETURN.0 => KeyCode::Enter,
        x if x == VK_ESCAPE.0 => KeyCode::Esc,
        x if x == VK_BACK.0 => KeyCode::Backspace,
        x if x == VK_TAB.0 => KeyCode::Tab,
        x if x == VK_PRIOR.0 => KeyCode::PageUp,
        x if x == VK_NEXT.0 => KeyCode::PageDown,
        x if x == VK_HOME.0 => KeyCode::Home,
        x if x == VK_END.0 => KeyCode::End,
        x if x == VK_DELETE.0 => KeyCode::ForwardDelete,
        x if x == VK_LEFT.0 => KeyCode::Left,
        x if x == VK_DOWN.0 => KeyCode::Down,
        x if x == VK_UP.0 => KeyCode::Up,
        x if x == VK_RIGHT.0 => KeyCode::Right,
        x if x == VK_F1.0 => KeyCode::F1,
        x if x == VK_F2.0 => KeyCode::F2,
        x if x == VK_F3.0 => KeyCode::F3,
        x if x == VK_F4.0 => KeyCode::F4,
        x if x == VK_F5.0 => KeyCode::F5,
        x if x == VK_F6.0 => KeyCode::F6,
        x if x == VK_F7.0 => KeyCode::F7,
        x if x == VK_F8.0 => KeyCode::F8,
        x if x == VK_F9.0 => KeyCode::F9,
        x if x == VK_F10.0 => KeyCode::F10,
        x if x == VK_F11.0 => KeyCode::F11,
        x if x == VK_F12.0 => KeyCode::F12,
        x if x == VK_F13.0 => KeyCode::F13,
        x if x == VK_F14.0 => KeyCode::F14,
        x if x == VK_F15.0 => KeyCode::F15,
        x if x == VK_F16.0 => KeyCode::F16,
        x if x == VK_F17.0 => KeyCode::F17,
        x if x == VK_F18.0 => KeyCode::F18,
        x if x == VK_F19.0 => KeyCode::F19,
        x if x == VK_F20.0 => KeyCode::F20,
        x if x == VK_NUMPAD0.0 => KeyCode::Keypad0,
        x if x == VK_NUMPAD1.0 => KeyCode::Keypad1,
        x if x == VK_NUMPAD2.0 => KeyCode::Keypad2,
        x if x == VK_NUMPAD3.0 => KeyCode::Keypad3,
        x if x == VK_NUMPAD4.0 => KeyCode::Keypad4,
        x if x == VK_NUMPAD5.0 => KeyCode::Keypad5,
        x if x == VK_NUMPAD6.0 => KeyCode::Keypad6,
        x if x == VK_NUMPAD7.0 => KeyCode::Keypad7,
        x if x == VK_NUMPAD8.0 => KeyCode::Keypad8,
        x if x == VK_NUMPAD9.0 => KeyCode::Keypad9,
        x if x == VK_CLEAR.0 => KeyCode::KeypadClear,
        x if x == VK_DECIMAL.0 => KeyCode::KeypadDecimalMark,
        x if x == VK_DIVIDE.0 => KeyCode::KeypadDivide,
        x if x == VK_SUBTRACT.0 => KeyCode::KeypadMinus,
        x if x == VK_MULTIPLY.0 => KeyCode::KeypadMultiply,
        x if x == VK_ADD.0 => KeyCode::KeypadPlus,
        _ => return None,
    })
}
