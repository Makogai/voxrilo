//! Global shortcuts through Carbon's `RegisterEventHotKey`: macOS tells us only
//! about our own combination, so no other keystroke is ever seen and no
//! permission is needed.

use crate::{
    Error, Result, Window,
    shell::{UiEvent, push_event},
};
use objc2_app_kit::NSEventModifierFlags;
use std::{cell::RefCell, ffi::c_void, ptr, sync::Once};

/// The Escape key, as the panel reports it.
pub const ESCAPE_KEY: u16 = 0x1B;

/// The panel never reports Shift and the like alone.
pub fn is_modifier_key(_key: u16) -> bool {
    false
}

/// Tried in order when the user has not chosen a shortcut.
pub const CANDIDATES: [&str; 5] = [
    "Ctrl+Option+D",
    "Ctrl+Option+Space",
    "Ctrl+Shift+F9",
    "Ctrl+Option+F9",
    "Ctrl+Shift+F11",
];

const SPACE_KEY: u16 = 0x20;
const F1: u16 = 0x70;
/// Key codes of F1 to F20.
const FUNCTION_KEYS: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];
/// Key codes of A to Z on an American keyboard.
const LETTERS: [u16; 26] = [
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
];
/// Key codes of 0 to 9.
const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
const SPACE_CODE: u16 = 49;
const ESCAPE_CODE: u16 = 53;

/// Keys are stored as upper-case letters, digits, or the numbers Windows uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    ctrl: bool,
    option: bool,
    shift: bool,
    cmd: bool,
    key: u16,
}

impl Shortcut {
    pub const ESCAPE: Self = Self {
        ctrl: false,
        option: false,
        shift: false,
        cmd: false,
        key: ESCAPE_KEY,
    };

    /// Reads forms such as `Ctrl+Option+D`. At least one modifier is required,
    /// except for function keys, so that ordinary typing keeps working.
    pub fn parse(text: &str) -> Option<Self> {
        let mut shortcut = Self {
            key: 0,
            ..Self::ESCAPE
        };
        for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" => shortcut.ctrl = true,
                "option" | "alt" => shortcut.option = true,
                "shift" => shortcut.shift = true,
                "cmd" => shortcut.cmd = true,
                key if shortcut.key == 0 => shortcut.key = key_named(key)?,
                _ => return None,
            }
        }
        let modified = shortcut.ctrl || shortcut.option || shortcut.cmd;
        (shortcut.key != 0 && (modified || shortcut.is_function_key())).then_some(shortcut)
    }

    /// From a key press. `None` if the key cannot be used, or would block typing.
    pub fn from_keys(key: u16, ctrl: bool, alt: bool, shift: bool, win: bool) -> Option<Self> {
        let known = Self {
            ctrl,
            option: alt,
            shift,
            cmd: win,
            key,
        };
        // The text form decides which keys are supported.
        Self::parse(&known.to_string()).filter(|parsed| *parsed == known)
    }

    fn is_function_key(self) -> bool {
        (F1..F1 + FUNCTION_KEYS.len() as u16).contains(&self.key)
    }

    /// Whether the shortcut is down right now.
    pub fn is_held(self) -> bool {
        HELD.with_borrow(|held| held.contains(&self))
    }

    /// Whether this types a character: Option turns most keys into symbols.
    pub fn types_a_character(self) -> bool {
        if self.ctrl || self.cmd || !self.option || self.is_function_key() {
            return false;
        }
        let shift = if self.shift { SHIFT } else { 0 };
        translate(self.code(), OPTION | shift, Layout::Current).is_some_and(|c| !c.is_control())
    }

    /// The key that has this letter on the user's keyboard.
    fn code(self) -> u16 {
        match self.key {
            SPACE_KEY => SPACE_CODE,
            ESCAPE_KEY => ESCAPE_CODE,
            key if self.is_function_key() => FUNCTION_KEYS[usize::from(key - F1)],
            key => {
                let american = match key {
                    0x30..=0x39 => DIGITS[usize::from(key - 0x30)],
                    _ => LETTERS[usize::from(key.saturating_sub(0x41)).min(25)],
                };
                (0..128)
                    .find(|code| key_at(*code) == Some(key))
                    .unwrap_or(american)
            }
        }
    }

    fn modifiers(self) -> u32 {
        [
            (self.ctrl, CONTROL),
            (self.option, OPTION),
            (self.shift, SHIFT),
            (self.cmd, COMMAND),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(0, |all, (_, one)| all | one)
    }

    /// As menus show it.
    pub(crate) fn menu_form(self) -> (String, NSEventModifierFlags) {
        let flags = [
            (self.ctrl, NSEventModifierFlags::Control),
            (self.option, NSEventModifierFlags::Option),
            (self.shift, NSEventModifierFlags::Shift),
            (self.cmd, NSEventModifierFlags::Command),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(NSEventModifierFlags::empty(), |all, (_, one)| all | one);
        // AppKit gives function keys characters of their own.
        let key = if self.is_function_key() {
            char::from_u32(0xF704 + u32::from(self.key - F1))
        } else {
            char::from_u32(self.key.into()).map(|c| c.to_ascii_lowercase())
        };
        (key.map(String::from).unwrap_or_default(), flags)
    }
}

impl std::fmt::Display for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.option, "Option"),
            (self.shift, "Shift"),
            (self.cmd, "Cmd"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            SPACE_KEY => f.write_str("Space"),
            ESCAPE_KEY => f.write_str("Esc"),
            key if self.is_function_key() => write!(f, "F{}", key - F1 + 1),
            key => write!(f, "{}", char::from(key as u8)),
        }
    }
}

fn key_named(name: &str) -> Option<u16> {
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        let count = FUNCTION_KEYS.len() as u16;
        return (1..=count).contains(&n).then_some(F1 - 1 + n);
    }
    match name.as_bytes() {
        b"space" => Some(SPACE_KEY),
        [c] if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase().into()),
        _ => None,
    }
}

/// Which key of ours has a macOS key code. Keyboards for other scripts have a
/// Latin layout beside them, which counts here.
pub(crate) fn key_at(code: u16) -> Option<u16> {
    match code {
        SPACE_CODE => return Some(SPACE_KEY),
        ESCAPE_CODE => return Some(ESCAPE_KEY),
        _ => {}
    }
    if let Some(i) = FUNCTION_KEYS.iter().position(|c| *c == code) {
        return Some(F1 + i as u16);
    }
    // French keyboards need Shift for digits, but their place is the same.
    if let Some(digit) = DIGITS.iter().position(|c| *c == code) {
        return Some(0x30 + digit as u16);
    }
    translate(code, 0, Layout::Latin)
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_uppercase() as u16)
}

const COMMAND: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;

#[derive(Clone, Copy)]
enum Layout {
    Current,
    Latin,
}

/// What a key types on a keyboard layout.
fn translate(code: u16, modifiers: u32, layout: Layout) -> Option<char> {
    const DISPLAY: u16 = 3;
    const NO_DEAD_KEYS: u32 = 1;
    let (mut dead, mut count, mut typed) = (0, 0, [0_u16; 4]);
    // SAFETY: the layout data lives as long as its source, which is released
    // last; all buffers are valid for the call.
    let status = unsafe {
        let source = match layout {
            Layout::Current => TISCopyCurrentKeyboardLayoutInputSource(),
            Layout::Latin => TISCopyCurrentASCIICapableKeyboardLayoutInputSource(),
        };
        if source.is_null() {
            return None;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let status = if data.is_null() {
            -1
        } else {
            UCKeyTranslate(
                CFDataGetBytePtr(data),
                code,
                DISPLAY,
                (modifiers >> 8) & 0xFF,
                LMGetKbdType().into(),
                NO_DEAD_KEYS,
                &mut dead,
                typed.len(),
                &mut count,
                typed.as_mut_ptr(),
            )
        };
        CFRelease(source);
        status
    };
    if status != 0 || count == 0 {
        return None;
    }
    char::decode_utf16(typed).next()?.ok()
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const PRESSED: u32 = 5;
const RELEASED: u32 = 6;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"Vxrl");
/// Fail if another app already owns the combination.
const EXCLUSIVE: u32 = 1;

type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const u8,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        room: usize,
        count: *mut usize,
        typed: *mut u16,
    ) -> i32;
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        types: *const EventType,
        data: *mut c_void,
        installed: *mut *mut c_void,
    ) -> i32;
    fn GetEventKind(event: *mut c_void) -> u32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: usize,
        actual_size: *mut usize,
        value: *mut HotKeyId,
    ) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        registered: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(registered: *mut c_void) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(object: *const c_void);
}

thread_local! {
    static REGISTERED: RefCell<Vec<(i32, Shortcut)>> = const { RefCell::new(Vec::new()) };
    static HELD: RefCell<Vec<Shortcut>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn on_hot_key(_next: *mut c_void, event: *mut c_void, _data: *mut c_void) -> i32 {
    let mut key = HotKeyId::default();
    // SAFETY: Carbon passes a valid event; the size matches the value.
    let (status, kind) = unsafe {
        let status = GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<HotKeyId>(),
            ptr::null_mut(),
            &mut key,
        );
        (status, GetEventKind(event))
    };
    let id = key.id as i32;
    let known = REGISTERED.with_borrow(|all| all.iter().find(|(i, _)| *i == id).map(|(_, s)| *s));
    let Some(shortcut) = known.filter(|_| status == 0) else {
        return status;
    };
    HELD.with_borrow_mut(|held| {
        held.retain(|s| *s != shortcut);
        if kind == PRESSED {
            held.push(shortcut);
        }
    });
    if kind == PRESSED {
        push_event(UiEvent::Hotkey(id));
    }
    0
}

/// A registered shortcut; dropping it gives the combination back.
pub struct Registration {
    handle: *mut c_void,
    id: i32,
    shortcut: Shortcut,
}

impl Registration {
    /// Fails if another program already owns the combination.
    pub fn new(_window: Window, id: i32, shortcut: Shortcut) -> Result<Self> {
        static HANDLER: Once = Once::new();
        let mut handle = ptr::null_mut();
        // SAFETY: called on the main thread, where the handler runs too.
        let status = unsafe {
            HANDLER.call_once(|| {
                let types = [PRESSED, RELEASED].map(|kind| EventType {
                    class: KEYBOARD,
                    kind,
                });
                InstallEventHandler(
                    GetApplicationEventTarget(),
                    on_hot_key,
                    types.len(),
                    types.as_ptr(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
            });
            let name = HotKeyId {
                signature: SIGNATURE,
                id: id as u32,
            };
            RegisterEventHotKey(
                shortcut.code().into(),
                shortcut.modifiers(),
                name,
                GetApplicationEventTarget(),
                EXCLUSIVE,
                &mut handle,
            )
        };
        if status != 0 || handle.is_null() {
            let message = format!("{shortcut} is not available (code {status})");
            return Err(Error::new(message));
        }
        REGISTERED.with_borrow_mut(|all| all.push((id, shortcut)));
        Ok(Self {
            handle,
            id,
            shortcut,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: registered above and given back once.
        unsafe { UnregisterEventHotKey(self.handle) };
        let own = (self.id, self.shortcut);
        REGISTERED.with_borrow_mut(|all| all.retain(|r| *r != own));
        HELD.with_borrow_mut(|held| held.retain(|s| *s != self.shortcut));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_survive_a_round_trip() {
        for text in CANDIDATES.into_iter().chain(["F9", "Shift+Cmd+5"]) {
            let shortcut = Shortcut::parse(text).unwrap();
            assert_eq!(shortcut.to_string(), text);
        }
        // As written on Windows.
        assert_eq!(
            Shortcut::parse(" ctrl + ALT + d ").unwrap().to_string(),
            "Ctrl+Option+D"
        );
    }

    #[test]
    fn pressed_keys_become_shortcuts() {
        let made = Shortcut::from_keys(0x44, true, true, false, false);
        assert_eq!(made, Shortcut::parse("Ctrl+Option+D"));
        assert_eq!(Shortcut::from_keys(0x44, false, false, true, false), None);
        assert_eq!(Shortcut::from_keys(0, true, false, false, false), None);
    }

    #[test]
    fn unusable_shortcuts_are_refused() {
        for text in [
            "",
            "D",
            "Shift+D",
            "Ctrl",
            "Ctrl+Option",
            "Ctrl+A+B",
            "Ctrl+F25",
            "Ctrl+Ž",
        ] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }

    #[test]
    fn menus_show_the_same_combination() {
        let (key, flags) = Shortcut::parse("Ctrl+Option+D").unwrap().menu_form();
        assert_eq!(key, "d");
        assert_eq!(
            flags,
            NSEventModifierFlags::Control | NSEventModifierFlags::Option
        );
    }
}
