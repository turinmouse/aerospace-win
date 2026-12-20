use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Modifiers {
    pub alt: bool,
    pub ctrl: bool,
    pub cmd: bool,
    pub shift: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        alt: false,
        ctrl: false,
        cmd: false,
        shift: false,
    };

    pub fn parse_single(s: &str) -> Option<Self> {
        match s {
            "alt" => Some(Self { alt: true, ..Self::NONE }),
            "ctrl" => Some(Self { ctrl: true, ..Self::NONE }),
            "cmd" => Some(Self { cmd: true, ..Self::NONE }),
            "shift" => Some(Self { shift: true, ..Self::NONE }),
            _ => None,
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            alt: self.alt || other.alt,
            ctrl: self.ctrl || other.ctrl,
            cmd: self.cmd || other.cmd,
            shift: self.shift || other.shift,
        }
    }

    pub fn parts(self) -> Vec<&'static str> {
        let mut out = Vec::with_capacity(4);
        if self.alt {
            out.push("alt");
        }
        if self.ctrl {
            out.push("ctrl");
        }
        if self.cmd {
            out.push("cmd");
        }
        if self.shift {
            out.push("shift");
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyCode {
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
    Minus,
    Equal,
    LeftSquareBracket,
    RightSquareBracket,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    Backtick,
    SectionSign,
    Space,
    Enter,
    Esc,
    Backspace,
    Tab,
    PageUp,
    PageDown,
    Home,
    End,
    ForwardDelete,
    Left,
    Down,
    Up,
    Right,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10,
    F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
    Keypad0, Keypad1, Keypad2, Keypad3, Keypad4,
    Keypad5, Keypad6, Keypad7, Keypad8, Keypad9,
    KeypadClear,
    KeypadDecimalMark,
    KeypadDivide,
    KeypadEnter,
    KeypadEqual,
    KeypadMinus,
    KeypadMultiply,
    KeypadPlus,
}

impl KeyCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "a", Self::B => "b", Self::C => "c", Self::D => "d",
            Self::E => "e", Self::F => "f", Self::G => "g", Self::H => "h",
            Self::I => "i", Self::J => "j", Self::K => "k", Self::L => "l",
            Self::M => "m", Self::N => "n", Self::O => "o", Self::P => "p",
            Self::Q => "q", Self::R => "r", Self::S => "s", Self::T => "t",
            Self::U => "u", Self::V => "v", Self::W => "w", Self::X => "x",
            Self::Y => "y", Self::Z => "z",
            Self::Num0 => "0", Self::Num1 => "1", Self::Num2 => "2", Self::Num3 => "3",
            Self::Num4 => "4", Self::Num5 => "5", Self::Num6 => "6", Self::Num7 => "7",
            Self::Num8 => "8", Self::Num9 => "9",
            Self::Minus => "minus",
            Self::Equal => "equal",
            Self::LeftSquareBracket => "leftSquareBracket",
            Self::RightSquareBracket => "rightSquareBracket",
            Self::Backslash => "backslash",
            Self::Semicolon => "semicolon",
            Self::Quote => "quote",
            Self::Comma => "comma",
            Self::Period => "period",
            Self::Slash => "slash",
            Self::Backtick => "backtick",
            Self::SectionSign => "sectionSign",
            Self::Space => "space",
            Self::Enter => "enter",
            Self::Esc => "esc",
            Self::Backspace => "backspace",
            Self::Tab => "tab",
            Self::PageUp => "pageUp",
            Self::PageDown => "pageDown",
            Self::Home => "home",
            Self::End => "end",
            Self::ForwardDelete => "forwardDelete",
            Self::Left => "left",
            Self::Down => "down",
            Self::Up => "up",
            Self::Right => "right",
            Self::F1 => "f1", Self::F2 => "f2", Self::F3 => "f3", Self::F4 => "f4",
            Self::F5 => "f5", Self::F6 => "f6", Self::F7 => "f7", Self::F8 => "f8",
            Self::F9 => "f9", Self::F10 => "f10", Self::F11 => "f11", Self::F12 => "f12",
            Self::F13 => "f13", Self::F14 => "f14", Self::F15 => "f15", Self::F16 => "f16",
            Self::F17 => "f17", Self::F18 => "f18", Self::F19 => "f19", Self::F20 => "f20",
            Self::Keypad0 => "keypad0", Self::Keypad1 => "keypad1", Self::Keypad2 => "keypad2",
            Self::Keypad3 => "keypad3", Self::Keypad4 => "keypad4", Self::Keypad5 => "keypad5",
            Self::Keypad6 => "keypad6", Self::Keypad7 => "keypad7", Self::Keypad8 => "keypad8",
            Self::Keypad9 => "keypad9",
            Self::KeypadClear => "keypadClear",
            Self::KeypadDecimalMark => "keypadDecimalMark",
            Self::KeypadDivide => "keypadDivide",
            Self::KeypadEnter => "keypadEnter",
            Self::KeypadEqual => "keypadEqual",
            Self::KeypadMinus => "keypadMinus",
            Self::KeypadMultiply => "keypadMultiply",
            Self::KeypadPlus => "keypadPlus",
        }
    }

    pub fn parse_qwerty(s: &str) -> Option<Self> {
        Some(match s {
            "a" => Self::A, "b" => Self::B, "c" => Self::C, "d" => Self::D,
            "e" => Self::E, "f" => Self::F, "g" => Self::G, "h" => Self::H,
            "i" => Self::I, "j" => Self::J, "k" => Self::K, "l" => Self::L,
            "m" => Self::M, "n" => Self::N, "o" => Self::O, "p" => Self::P,
            "q" => Self::Q, "r" => Self::R, "s" => Self::S, "t" => Self::T,
            "u" => Self::U, "v" => Self::V, "w" => Self::W, "x" => Self::X,
            "y" => Self::Y, "z" => Self::Z,
            "0" => Self::Num0, "1" => Self::Num1, "2" => Self::Num2, "3" => Self::Num3,
            "4" => Self::Num4, "5" => Self::Num5, "6" => Self::Num6, "7" => Self::Num7,
            "8" => Self::Num8, "9" => Self::Num9,
            "minus" => Self::Minus,
            "equal" => Self::Equal,
            "leftSquareBracket" => Self::LeftSquareBracket,
            "rightSquareBracket" => Self::RightSquareBracket,
            "backslash" => Self::Backslash,
            "semicolon" => Self::Semicolon,
            "quote" => Self::Quote,
            "comma" => Self::Comma,
            "period" => Self::Period,
            "slash" => Self::Slash,
            "backtick" => Self::Backtick,
            "sectionSign" => Self::SectionSign,
            "space" => Self::Space,
            "enter" => Self::Enter,
            "esc" => Self::Esc,
            "backspace" => Self::Backspace,
            "tab" => Self::Tab,
            "pageUp" => Self::PageUp,
            "pageDown" => Self::PageDown,
            "home" => Self::Home,
            "end" => Self::End,
            "forwardDelete" => Self::ForwardDelete,
            "left" => Self::Left,
            "down" => Self::Down,
            "up" => Self::Up,
            "right" => Self::Right,
            "f1" => Self::F1, "f2" => Self::F2, "f3" => Self::F3, "f4" => Self::F4,
            "f5" => Self::F5, "f6" => Self::F6, "f7" => Self::F7, "f8" => Self::F8,
            "f9" => Self::F9, "f10" => Self::F10, "f11" => Self::F11, "f12" => Self::F12,
            "f13" => Self::F13, "f14" => Self::F14, "f15" => Self::F15, "f16" => Self::F16,
            "f17" => Self::F17, "f18" => Self::F18, "f19" => Self::F19, "f20" => Self::F20,
            "keypad0" => Self::Keypad0, "keypad1" => Self::Keypad1, "keypad2" => Self::Keypad2,
            "keypad3" => Self::Keypad3, "keypad4" => Self::Keypad4, "keypad5" => Self::Keypad5,
            "keypad6" => Self::Keypad6, "keypad7" => Self::Keypad7, "keypad8" => Self::Keypad8,
            "keypad9" => Self::Keypad9,
            "keypadClear" => Self::KeypadClear,
            "keypadDecimalMark" => Self::KeypadDecimalMark,
            "keypadDivide" => Self::KeypadDivide,
            "keypadEnter" => Self::KeypadEnter,
            "keypadEqual" => Self::KeypadEqual,
            "keypadMinus" => Self::KeypadMinus,
            "keypadMultiply" => Self::KeypadMultiply,
            "keypadPlus" => Self::KeypadPlus,
            _ => return None,
        })
    }

    pub fn all() -> &'static [Self] {
        use KeyCode::*;
        &[
            A, B, C, D, E, F, G, H, I, J, K, L, M,
            N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
            Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
            Minus, Equal, LeftSquareBracket, RightSquareBracket, Backslash,
            Semicolon, Quote, Comma, Period, Slash, Backtick, SectionSign,
            Space, Enter, Esc, Backspace, Tab, PageUp, PageDown, Home, End, ForwardDelete,
            Left, Down, Up, Right,
            F1, F2, F3, F4, F5, F6, F7, F8, F9, F10,
            F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
            Keypad0, Keypad1, Keypad2, Keypad3, Keypad4,
            Keypad5, Keypad6, Keypad7, Keypad8, Keypad9,
            KeypadClear, KeypadDecimalMark, KeypadDivide, KeypadEnter,
            KeypadEqual, KeypadMinus, KeypadMultiply, KeypadPlus,
        ]
    }
}

impl fmt::Display for KeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum KeyMappingPreset {
    #[default]
    Qwerty,
    Dvorak,
    Colemak,
}

impl KeyMappingPreset {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "qwerty" => Some(Self::Qwerty),
            "dvorak" => Some(Self::Dvorak),
            "colemak" => Some(Self::Colemak),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMapping {
    pub preset: KeyMappingPreset,
    pub key_notation_to_key_code: IndexMap<String, KeyCode>,
}

impl Default for KeyMapping {
    fn default() -> Self {
        Self {
            preset: KeyMappingPreset::Qwerty,
            key_notation_to_key_code: IndexMap::new(),
        }
    }
}

impl KeyMapping {
    pub fn resolve(&self) -> IndexMap<String, KeyCode> {
        let mut map: IndexMap<String, KeyCode> = KeyCode::all()
            .iter()
            .map(|&k| (k.as_str().to_string(), k))
            .collect();

        match self.preset {
            KeyMappingPreset::Qwerty => {}
            KeyMappingPreset::Dvorak => {
                let overrides = [
                    ("leftSquareBracket", KeyCode::Minus),
                    ("rightSquareBracket", KeyCode::Equal),
                    ("quote", KeyCode::Q),
                    ("comma", KeyCode::W),
                    ("period", KeyCode::E),
                    ("p", KeyCode::R),
                    ("y", KeyCode::T),
                    ("f", KeyCode::Y),
                    ("g", KeyCode::U),
                    ("c", KeyCode::I),
                    ("r", KeyCode::O),
                    ("l", KeyCode::P),
                    ("slash", KeyCode::LeftSquareBracket),
                    ("equal", KeyCode::RightSquareBracket),
                    ("backslash", KeyCode::Backslash),
                    ("a", KeyCode::A),
                    ("o", KeyCode::S),
                    ("e", KeyCode::D),
                    ("u", KeyCode::F),
                    ("i", KeyCode::G),
                    ("d", KeyCode::H),
                    ("h", KeyCode::J),
                    ("t", KeyCode::K),
                    ("n", KeyCode::L),
                    ("s", KeyCode::Semicolon),
                    ("minus", KeyCode::Quote),
                    ("semicolon", KeyCode::Z),
                    ("q", KeyCode::X),
                    ("j", KeyCode::C),
                    ("k", KeyCode::V),
                    ("x", KeyCode::B),
                    ("b", KeyCode::N),
                    ("m", KeyCode::M),
                    ("w", KeyCode::Comma),
                    ("v", KeyCode::Period),
                    ("z", KeyCode::Slash),
                ];
                for (notation, code) in overrides {
                    map.insert(notation.to_string(), code);
                }
            }
            KeyMappingPreset::Colemak => {
                let overrides = [
                    ("f", KeyCode::E),
                    ("p", KeyCode::R),
                    ("g", KeyCode::T),
                    ("j", KeyCode::Y),
                    ("l", KeyCode::U),
                    ("u", KeyCode::I),
                    ("y", KeyCode::O),
                    ("semicolon", KeyCode::P),
                    ("r", KeyCode::S),
                    ("s", KeyCode::D),
                    ("t", KeyCode::F),
                    ("d", KeyCode::G),
                    ("n", KeyCode::J),
                    ("e", KeyCode::K),
                    ("i", KeyCode::L),
                    ("o", KeyCode::Semicolon),
                    ("k", KeyCode::N),
                ];
                for (notation, code) in overrides {
                    map.insert(notation.to_string(), code);
                }
            }
        }

        for (notation, &code) in &self.key_notation_to_key_code {
            map.insert(notation.clone(), code);
        }

        map
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PhysicalHotkey {
    pub modifiers: Modifiers,
    pub key_code: KeyCode,
}

impl PhysicalHotkey {
    pub fn description_with_key_code(&self) -> String {
        let mut parts = self.modifiers.parts();
        parts.push(self.key_code.as_str());
        parts.join("-")
    }
}

pub fn parse_binding_key(
    raw: &str,
    resolved_key_map: &IndexMap<String, KeyCode>,
) -> Result<(PhysicalHotkey, String), String> {
    let segments: Vec<&str> = raw.split('-').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err("Can't parse modifiers in binding: empty binding".to_string());
    }
    let key_notation = *segments.last().unwrap();
    let mut modifiers = Modifiers::NONE;
    for &mod_str in &segments[..segments.len() - 1] {
        let m = Modifiers::parse_single(mod_str)
            .ok_or_else(|| format!("Can't parse modifiers in '{raw}' binding: unknown modifier '{mod_str}'"))?;
        modifiers = modifiers.union(m);
    }
    let key_code = *resolved_key_map
        .get(key_notation)
        .ok_or_else(|| format!("Can't parse key '{key_notation}' in '{raw}' binding"))?;

    let mut desc_parts: Vec<&str> = modifiers.parts();
    desc_parts.push(key_notation);
    let description_with_key_notation = desc_parts.join("-");

    Ok((
        PhysicalHotkey {
            modifiers,
            key_code,
        },
        description_with_key_notation,
    ))
}
