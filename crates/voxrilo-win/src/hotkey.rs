//! Global shortcuts through `RegisterHotKey`: Windows tells us only about our
//! own combination, so no other keystroke is ever seen.

use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyboardLayoutList, HKL, HOT_KEY_MODIFIERS, MAPVK_VK_TO_VSC, MOD_ALT,
        MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, MapVirtualKeyExW, RegisterHotKey,
        ToUnicodeEx, UnregisterHotKey, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT,
    },
};

/// The Escape key, as the panel reports it.
pub const ESCAPE_KEY: u16 = 0x1B;

/// Whether a key only starts a combination: Shift, Ctrl, Alt or Win.
pub fn is_modifier_key(key: u16) -> bool {
    matches!(key, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Tried in order when the user has not chosen a shortcut.
pub const CANDIDATES: [&str; 5] = [
    "Ctrl+Alt+D",
    "Ctrl+Alt+Space",
    "Ctrl+Shift+F9",
    "Ctrl+Alt+F9",
    "Ctrl+Shift+F11",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    key: u16,
}

impl Shortcut {
    pub const ESCAPE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        key: VK_ESCAPE.0,
    };

    /// Reads forms such as `Ctrl+Alt+D`. At least one modifier is required, except
    /// for function keys, so that ordinary typing keeps working.
    pub fn parse(text: &str) -> Option<Self> {
        let mut shortcut = Self {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: 0,
        };
        for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" => shortcut.ctrl = true,
                "alt" => shortcut.alt = true,
                "shift" => shortcut.shift = true,
                "win" => shortcut.win = true,
                key if shortcut.key == 0 => shortcut.key = key_code(key)?,
                _ => return None,
            }
        }
        let function_key = (0x70..=0x87).contains(&shortcut.key);
        let modified = shortcut.ctrl || shortcut.alt || shortcut.win;
        (shortcut.key != 0 && (modified || function_key)).then_some(shortcut)
    }

    /// From a key press. `None` if the key cannot be used, or would block typing.
    pub fn from_keys(key: u16, ctrl: bool, alt: bool, shift: bool, win: bool) -> Option<Self> {
        let known = Self {
            ctrl,
            alt,
            shift,
            win,
            key,
        };
        // The text form decides which keys are supported.
        Self::parse(&known.to_string()).filter(|parsed| *parsed == known)
    }

    /// Whether the main key is down right now. Polled only while a shortcut is
    /// held, because `RegisterHotKey` does not report releases.
    pub fn is_held(self) -> bool {
        // SAFETY: no preconditions.
        unsafe { GetAsyncKeyState(self.key.into()) < 0 }
    }

    /// Whether this types a character on an installed layout. Ctrl+Alt equals
    /// AltGr, so on many European layouts such a shortcut would block a letter.
    pub fn types_a_character(self) -> bool {
        // SAFETY: the buffers match the lengths Windows is given.
        unsafe {
            let count = usize::try_from(GetKeyboardLayoutList(None)).unwrap_or(0);
            let mut layouts = vec![HKL::default(); count];
            GetKeyboardLayoutList(Some(&mut layouts));
            layouts.into_iter().any(|layout| self.types_on(layout))
        }
    }

    fn types_on(self, layout: HKL) -> bool {
        const DOWN: u8 = 0x80;
        /// Leaves the keyboard's dead-key state alone.
        const KEEP_STATE: u32 = 1 << 2;
        if !(self.ctrl && self.alt) || self.win {
            return false;
        }
        let mut keys = [0_u8; 256];
        keys[usize::from(VK_CONTROL.0)] = DOWN;
        keys[usize::from(VK_MENU.0)] = DOWN;
        if self.shift {
            keys[usize::from(VK_SHIFT.0)] = DOWN;
        }
        let mut typed = [0_u16; 8];
        // SAFETY: all buffers are valid for the call.
        let count = unsafe {
            let scan = MapVirtualKeyExW(self.key.into(), MAPVK_VK_TO_VSC, Some(layout));
            ToUnicodeEx(
                self.key.into(),
                scan,
                &keys,
                &mut typed,
                KEEP_STATE,
                Some(layout),
            )
        };
        // Negative means a dead key, which types too.
        count < 0 || (count > 0 && typed[0] >= 0x20)
    }

    fn modifiers(self) -> HOT_KEY_MODIFIERS {
        [
            (self.ctrl, MOD_CONTROL),
            (self.alt, MOD_ALT),
            (self.shift, MOD_SHIFT),
            (self.win, MOD_WIN),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(MOD_NOREPEAT, |all, (_, one)| all | one)
    }
}

impl std::fmt::Display for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            0x20 => f.write_str("Space"),
            0x1B => f.write_str("Esc"),
            key @ 0x70..=0x87 => write!(f, "F{}", key - 0x6F),
            key => write!(f, "{}", char::from(key as u8)),
        }
    }
}

fn key_code(name: &str) -> Option<u16> {
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then_some(0x6F + n);
    }
    match name.as_bytes() {
        b"space" => Some(0x20),
        [c] if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase().into()),
        _ => None,
    }
}

/// A registered shortcut; dropping it gives the combination back.
pub struct Registration {
    window: HWND,
    id: i32,
}

impl Registration {
    /// Fails if another program already owns the combination.
    pub fn new(window: HWND, id: i32, shortcut: Shortcut) -> windows::core::Result<Self> {
        // SAFETY: `window` belongs to the calling thread.
        unsafe { RegisterHotKey(Some(window), id, shortcut.modifiers(), shortcut.key.into())? };
        Ok(Self { window, id })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: matches the registration above. Failure means it is already gone.
        let _ = unsafe { UnregisterHotKey(Some(self.window), self.id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_survive_a_round_trip() {
        for text in CANDIDATES.into_iter().chain(["F9", "Win+Shift+5"]) {
            let shortcut = Shortcut::parse(text).unwrap();
            assert_eq!(
                Shortcut::parse(&shortcut.to_string()),
                Some(shortcut),
                "{text}"
            );
        }
        assert_eq!(
            Shortcut::parse(" ctrl + ALT + d ").unwrap().to_string(),
            "Ctrl+Alt+D"
        );
    }

    #[test]
    fn pressed_keys_become_shortcuts() {
        let made = Shortcut::from_keys(0x44, true, true, false, false);
        assert_eq!(made, Shortcut::parse("Ctrl+Alt+D"));
        assert_eq!(Shortcut::from_keys(0x44, false, false, true, false), None);
        // Left arrow and semicolon.
        assert_eq!(Shortcut::from_keys(0x25, true, false, false, false), None);
        assert_eq!(Shortcut::from_keys(0xBA, true, false, false, false), None);
    }

    #[test]
    fn unusable_shortcuts_are_refused() {
        for text in [
            "", "D", "Shift+D", "Ctrl", "Ctrl+Alt", "Ctrl+A+B", "Ctrl+F25", "Ctrl+Ž",
        ] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }
}
