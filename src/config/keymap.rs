// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Startup bindings shared by the viewer, native popups and shortcut labels.
use std::path::Path;
use std::sync::OnceLock;

use toml_edit::DocumentMut;
use winit::keyboard::KeyCode;
use winit::keyboard::ModifiersState;

use super::file;
use crate::Result;
use crate::render::Transform;
use crate::view::ViewMode;

const DEFAULTS: &str = include_str!("../../assets/keymap.toml");
static MAP: OnceLock<Keymap> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Previous,
    Next,
    Open,
    Copy,
    SaveAs,
    ShowInFolder,
    Pause,
    Filter,
    Exit,
    Transform(Transform),
    ResetEdits,
    Mode(ViewMode),
    ZoomIn,
    ZoomOut,
    Left,
    Right,
    Up,
    Down,
}

impl Action {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "previous_image" => Self::Previous,
            "next_image" => Self::Next,
            "open" => Self::Open,
            "copy" => Self::Copy,
            "save_as" => Self::SaveAs,
            "show_in_folder" => Self::ShowInFolder,
            "toggle_pause" => Self::Pause,
            "cycle_filter" => Self::Filter,
            "exit" => Self::Exit,
            "zoom_in" => Self::ZoomIn,
            "zoom_out" => Self::ZoomOut,
            "reset_edits" => Self::ResetEdits,
            "rotate_left" => Self::Transform(Transform::RotateLeft),
            "rotate_right" => Self::Transform(Transform::RotateRight),
            "flip_horizontal" => Self::Transform(Transform::FlipHorizontal),
            "flip_vertical" => Self::Transform(Transform::FlipVertical),
            "fit" => Self::Mode(ViewMode::Fit),
            "shrink_only" => Self::Mode(ViewMode::ShrinkOnly),
            "scroll_left" => Self::Left,
            "scroll_right" => Self::Right,
            "scroll_up" => Self::Up,
            "scroll_down" => Self::Down,
            _ => {
                let digit = name.strip_prefix("zoom_")?.strip_suffix("00")?;
                if digit.len() != 1 || digit == "0" {
                    return None;
                }
                Self::Mode(ViewMode::from_digit(digit.parse().ok()?)?)
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Key(KeyCode),
    WheelUp,
    WheelDown,
}

impl Input {
    fn display_label(self, label: &str) -> String {
        let symbol = match self {
            Self::Key(KeyCode::ArrowLeft) => "←",
            Self::Key(KeyCode::ArrowRight) => "→",
            Self::Key(KeyCode::ArrowUp) => "↑",
            Self::Key(KeyCode::ArrowDown) => "↓",
            _ => return label.to_owned(),
        };
        match label.rsplit_once('+') {
            Some((mods, _)) => format!("{}+{symbol}", mods.trim()),
            None => symbol.to_owned(),
        }
    }

    fn parse(name: &str) -> Option<Self> {
        use KeyCode::*;
        let name = name.trim().to_ascii_lowercase();
        match name.as_str() {
            "wheelup" => return Some(Self::WheelUp),
            "wheeldown" => return Some(Self::WheelDown),
            "right" | "→" => return Some(Self::Key(ArrowRight)),
            "left" | "←" => return Some(Self::Key(ArrowLeft)),
            "up" | "↑" => return Some(Self::Key(ArrowUp)),
            "down" | "↓" => return Some(Self::Key(ArrowDown)),
            "esc" => return Some(Self::Key(Escape)),
            _ => {}
        }

        macro_rules! keys {
            ($($code:ident),*) => {
                [$((stringify!($code), $code)),*]
            };
        }
        let keys = keys! {
            KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ,
            KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ, Digit0, Digit1, Digit2, Digit3, Digit4, Digit5,
            Digit6, Digit7, Digit8, Digit9, ArrowLeft, ArrowRight, ArrowUp, ArrowDown, Escape, Enter, Tab, Space,
            Backspace, PageUp, PageDown, Home, End, Insert, Delete, Minus, Equal, Comma, Period, Slash, Backslash,
            BracketLeft, BracketRight, Backquote, Quote, Semicolon, Numpad0, Numpad1, Numpad2, Numpad3, Numpad4,
            Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadAdd, NumpadSubtract, NumpadMultiply, NumpadDivide,
            NumpadEnter, F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
            F21, F22, F23, F24
        };
        keys.into_iter().find_map(|(label, code)| {
            let short = label
                .strip_prefix("Key")
                .or_else(|| label.strip_prefix("Digit"))
                .unwrap_or(label);
            (name.eq_ignore_ascii_case(short) || name.eq_ignore_ascii_case(label)).then_some(Self::Key(code))
        })
    }
}

fn chord(label: &str) -> Option<(ModifiersState, Input)> {
    let mut parts = label.split('+');
    let input = Input::parse(parts.next_back()?)?;
    let mut mods = ModifiersState::empty();
    for part in parts {
        let flag = match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ModifiersState::CONTROL,
            "shift" => ModifiersState::SHIFT,
            "alt" => ModifiersState::ALT,
            "super" => ModifiersState::SUPER,
            _ => return None,
        };
        if mods.contains(flag) {
            return None;
        }
        mods |= flag;
    }
    Some((mods, input))
}

struct Binding {
    chord: (ModifiersState, Input),
    action: Action,
    label: String,
}

pub struct Keymap(Vec<Binding>);

impl Keymap {
    fn parse(doc: &DocumentMut) -> Result<Self> {
        let mut map = Self(Vec::new());
        for (name, value) in doc.iter() {
            let action = Action::parse(name).ok_or_else(|| format!("unknown action {name}"))?;
            for entry in value.as_array().ok_or_else(|| format!("{name}: expected an array"))? {
                let label = entry.as_str().ok_or_else(|| format!("{name}: expected a string"))?;
                let chord = chord(label).ok_or_else(|| format!("{name}: invalid shortcut {label:?}"))?;
                if let Some(other) = map.lookup(chord.0, chord.1) {
                    return Err(format!("{name}: {label} already assigned to {other:?}").into());
                }
                map.0.push(Binding {
                    chord,
                    action,
                    label: chord.1.display_label(label),
                });
            }
        }
        Ok(map)
    }

    pub fn lookup(&self, mods: ModifiersState, input: Input) -> Option<Action> {
        self.0.iter().find(|b| b.chord == (mods, input)).map(|b| b.action)
    }

    pub fn primary(&self, action: Action) -> &str {
        self.0.iter().find(|b| b.action == action).map_or("", |b| &b.label)
    }
}

fn load(path: &Path, complete: bool) -> Result<Keymap> {
    let defaults: DocumentMut = DEFAULTS.parse()?;
    let (file, text) = file::ConfigFile::read(path)?;
    let Some(text) = text else {
        file.write(DEFAULTS)?;
        return Keymap::parse(&defaults);
    };
    let mut doc: DocumentMut = text.parse()?;
    for (name, item) in defaults.iter() {
        if !doc.contains_key(name) {
            doc.insert(name, item.clone());
        }
    }
    let map = Keymap::parse(&doc)?;
    if complete {
        file.write(&doc.to_string())?;
    }
    Ok(map)
}

pub fn complete(path: &Path) -> Result<()> {
    load(path, true).map(drop)
}

fn defaults() -> Keymap {
    Keymap::parse(&DEFAULTS.parse().unwrap()).unwrap()
}

pub(super) fn init() {
    MAP.get_or_init(|| {
        let Some(path) = file::path().map(|p| p.with_file_name("keymap.toml")) else {
            return defaults();
        };
        load(&path, false).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            defaults()
        })
    });
}

pub fn get() -> &'static Keymap {
    MAP.get_or_init(defaults)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bindings() {
        let map = defaults();
        for (label, expected) in [
            ("→", Action::Next),
            ("Right", Action::Next),
            ("WheelDown", Action::Next),
            ("WheelUp", Action::Previous),
            ("ctrl + o", Action::Open),
            ("Ctrl+Shift+S", Action::SaveAs),
            ("N", Action::Filter),
            ("Ctrl+WheelUp", Action::ZoomIn),
            ("Shift+WheelDown", Action::Right),
        ] {
            let (mods, input) = chord(label).unwrap();
            assert_eq!(map.lookup(mods, input), Some(expected));
        }

        for n in 0..=9 {
            let (mods, input) = chord(&format!("Ctrl+{n}")).unwrap();
            assert_eq!(map.lookup(mods, input), ViewMode::from_digit(n).map(Action::Mode));
        }
        assert_eq!(map.lookup(ModifiersState::ALT, Input::WheelDown), None);
    }

    #[test]
    fn arrow_labels_preserve_modifiers_and_bindings() {
        let doc = r#"
            previous_image = ["ArrowLeft", "WheelUp"]
            next_image = ["Ctrl+Right"]
            scroll_up = ["Shift+Alt+arrowup"]
            scroll_down = ["↓"]
            open = ["Ctrl+O"]
            zoom_in = ["Ctrl+WheelUp"]
        "#
        .parse()
        .unwrap();
        let map = Keymap::parse(&doc).unwrap();
        assert_eq!(map.primary(Action::Previous), "←");
        assert_eq!(map.primary(Action::Next), "Ctrl+→");
        assert_eq!(map.primary(Action::Up), "Shift+Alt+↑");
        assert_eq!(map.primary(Action::Down), "↓");
        assert_eq!(map.primary(Action::Open), "Ctrl+O");
        assert_eq!(map.primary(Action::ZoomIn), "Ctrl+WheelUp");
        assert_eq!(
            map.lookup(ModifiersState::CONTROL, Input::Key(KeyCode::ArrowRight)),
            Some(Action::Next)
        );
    }

    #[test]
    fn modifiers_and_aliases() {
        assert_eq!(chord("Alt+Ctrl+J"), chord("control + alt + KeyJ"));
        assert_eq!(
            chord("Shift+F12"),
            Some((ModifiersState::SHIFT, Input::Key(KeyCode::F12)))
        );
        assert_eq!(
            chord("Super+WheelDown"),
            Some((ModifiersState::SUPER, Input::WheelDown))
        );
        for label in ["", "Ctrl+", "Ctrl+Ctrl+A", "Ctrl+A+B", "F25", "unknown"] {
            assert_eq!(chord(label), None);
        }
    }

    #[test]
    fn invalid_bindings_are_rejected() {
        for text in [
            "unknown = []",
            "open = [1]",
            "copy = 'A'",
            "zoom_000 = []",
            "copy = ['Typo']",
            "open = ['Shift+Ctrl+A']\ncopy = ['Ctrl+Shift+a']",
            "open = ['ArrowRight', '→']",
        ] {
            assert!(Keymap::parse(&text.parse().unwrap()).is_err(), "{text}");
        }
    }
}
