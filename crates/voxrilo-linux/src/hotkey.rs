//! Global shortcuts. X11 tells us only about our own combination, and Wayland
//! desktops handle it themselves, so no other keystroke is ever seen.

use crate::{
    display::display,
    error::{Error, Result},
    keys, portal,
    shell::{Handle, UiEvent, push_event},
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use x11rb::protocol::{
    Event,
    xkb::{self, ConnectionExt as _},
    xproto::{ConnectionExt as _, GrabMode, ModMask},
};
use xkeysym::Keysym;

/// The Escape key, as the panel reports it.
pub const ESCAPE_KEY: u16 = 0x1B;
/// Stands for Shift, Ctrl and the like in the panel's reports.
const MODIFIER_KEY: u16 = 0x10;

/// Whether a key only starts a combination: Shift, Ctrl, Alt or Super.
pub fn is_modifier_key(key: u16) -> bool {
    key == MODIFIER_KEY
}

/// Tried in order when the user has not chosen a shortcut.
pub const CANDIDATES: [&str; 5] = [
    "Ctrl+Alt+D",
    "Ctrl+Alt+Space",
    "Ctrl+Shift+F9",
    "Ctrl+Alt+F9",
    "Ctrl+Shift+F11",
];

/// Keys have the same numbers as on Windows: letters and digits stand for
/// themselves, F1 is 0x70.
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
        key: ESCAPE_KEY,
    };

    /// Reads forms such as `Ctrl+Alt+D`. At least one modifier is required, except
    /// for function keys, so that ordinary typing keeps working.
    pub fn parse(text: &str) -> Option<Self> {
        let mut shortcut = Self {
            key: 0,
            ..Self::ESCAPE
        };
        for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" => shortcut.ctrl = true,
                "alt" => shortcut.alt = true,
                "shift" => shortcut.shift = true,
                "super" | "win" => shortcut.win = true,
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
    /// held.
    pub fn is_held(self) -> bool {
        if crate::on_wayland() {
            return portal::shortcut_is_held();
        }
        let down = || {
            let key = usize::from(self.keycode()?);
            let keys = display().ok()?.conn.query_keymap().ok()?.reply().ok()?.keys;
            Some(keys[key / 8] >> (key % 8) & 1 == 1)
        };
        down().unwrap_or(false)
    }

    /// Whether this types a character. AltGr is a key of its own here, unlike on
    /// Windows, so no shortcut with Ctrl, Alt or Super does.
    pub fn types_a_character(self) -> bool {
        false
    }

    fn keycode(self) -> Option<u8> {
        keys::keymap().ok()?.key_with(self.symbol())
    }

    fn symbol(self) -> u32 {
        match self.key {
            ESCAPE_KEY => Keysym::Escape.raw(),
            key @ 0x70..=0x87 => Keysym::F1.raw() + u32::from(key - 0x70),
            key => u32::from(key as u8).max(0x20) | letter_case(key),
        }
    }

    /// Bits of the X11 modifiers.
    fn modifiers(self) -> u16 {
        [
            (self.shift, ModMask::SHIFT),
            (self.ctrl, ModMask::CONTROL),
            (self.alt, ModMask::M1),
            (self.win, ModMask::M4),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(0, |all, (_, one)| all | u16::from(one))
    }

    /// The form that the portal for shortcuts reads.
    fn trigger(self) -> String {
        let mut text = String::new();
        for (on, name) in [
            (self.ctrl, "CTRL+"),
            (self.alt, "ALT+"),
            (self.shift, "SHIFT+"),
            (self.win, "LOGO+"),
        ] {
            if on {
                text.push_str(name);
            }
        }
        match self.key {
            0x20 => text.push_str("space"),
            0x70..=0x87 => text.push_str(&format!("F{}", self.key - 0x6F)),
            key => text.push(char::from(key as u8).to_ascii_lowercase()),
        }
        text
    }
}

/// Keys are found by their small letter.
fn letter_case(key: u16) -> u32 {
    if (0x41..=0x5A).contains(&key) {
        0x20
    } else {
        0
    }
}

impl std::fmt::Display for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Super"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            0x20 => f.write_str("Space"),
            ESCAPE_KEY => f.write_str("Esc"),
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

/// The number of a pressed key. 0 if no shortcut can use it.
pub(crate) fn number(symbol: Keysym) -> u16 {
    if symbol.is_modifier_key() || symbol == Keysym::ISO_Level3_Shift {
        return MODIFIER_KEY;
    }
    match symbol.raw() {
        c @ (0x30..=0x39 | 0x41..=0x5A) => c as u16,
        c @ 0x61..=0x7A => c as u16 - 0x20,
        0x20 => 0x20,
        c if c == Keysym::Escape.raw() => ESCAPE_KEY,
        c if (Keysym::F1.raw()..=Keysym::F24.raw()).contains(&c) => {
            0x70 + (c - Keysym::F1.raw()) as u16
        }
        _ => 0,
    }
}

/// Caps Lock and Num Lock must not matter.
const LOCKS: [u16; 4] = [0, 1 << 1, 1 << 4, 1 << 1 | 1 << 4];

/// A holding key repeats after two thirds of a second at most, then faster.
const REPEATS_WITHIN: Duration = Duration::from_secs(1);

struct Grab {
    id: i32,
    key: u8,
    modifiers: u16,
    /// When the key was last reported down.
    down: Option<Instant>,
}

thread_local! {
    static GRABS: RefCell<Vec<Grab>> = const { RefCell::new(Vec::new()) };
}

/// While a shortcut is down, X11 sends all keys to us, and some apps say that
/// their field lost the focus.
static HOLDING: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_holding() -> bool {
    HOLDING.load(Ordering::Relaxed)
}

fn update_holding(grabs: &[Grab]) {
    HOLDING.store(grabs.iter().any(|g| g.down.is_some()), Ordering::Relaxed);
}

/// A registered shortcut; dropping it gives the combination back.
pub struct Registration {
    /// `None` if the desktop handles it.
    id: Option<i32>,
}

impl Registration {
    /// Fails if another program already owns the combination.
    pub fn new(_: Handle, id: i32, shortcut: Shortcut) -> Result<Self> {
        if crate::on_wayland() {
            if shortcut == Shortcut::ESCAPE {
                return Err(Error::new("Wayland desktops do not lend out Escape"));
            }
            portal::bind_shortcut(id, &shortcut.trigger());
            return Ok(Self { id: None });
        }
        let display = display()?;
        let key = shortcut
            .keycode()
            .ok_or_else(|| Error::new(format!("no key for {shortcut} on this keyboard")))?;
        let modifiers = shortcut.modifiers();
        report_releases_once()?;
        for (i, lock) in LOCKS.into_iter().enumerate() {
            let grab = display.conn.grab_key(
                false,
                display.root,
                ModMask::from(modifiers | lock),
                key,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?;
            if let Err(e) = grab.check() {
                for lock in &LOCKS[..i] {
                    release(key, modifiers | lock);
                }
                return Err(e.into());
            }
        }
        GRABS.with_borrow_mut(|grabs| {
            grabs.push(Grab {
                id,
                key,
                modifiers,
                down: None,
            });
        });
        Ok(Self { id: Some(id) })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let Some(id) = self.id else {
            portal::pause_shortcut();
            return;
        };
        GRABS.with_borrow_mut(|grabs| {
            // Only the oldest: its successor may be registered already.
            if let Some(at) = grabs.iter().position(|g| g.id == id) {
                let grab = grabs.remove(at);
                for lock in LOCKS {
                    release(grab.key, grab.modifiers | lock);
                }
                update_holding(grabs);
            }
        });
    }
}

fn release(key: u8, modifiers: u16) {
    if let Ok(display) = display() {
        let _ = display
            .conn
            .ungrab_key(key, display.root, ModMask::from(modifiers));
        let _ = display.flush();
    }
}

/// Without this, a key held down also reports being released at each repeat.
pub(crate) fn report_releases_once() -> Result<()> {
    let conn = &display()?.conn;
    conn.xkb_use_extension(1, 0)?.reply()?;
    let flag = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
    let keyboard = xkb::ID::USE_CORE_KBD.into();
    conn.xkb_per_client_flags(
        keyboard,
        flag,
        flag,
        xkb::BoolCtrl::default(),
        xkb::BoolCtrl::default(),
        xkb::BoolCtrl::default(),
    )?
    .reply()?;
    Ok(())
}

pub(crate) fn on_event(event: &Event) -> bool {
    GRABS.with_borrow_mut(|grabs| match event {
        Event::KeyPress(e) => {
            let state = u16::from(e.state) & 0xFF & !LOCKS[3];
            let found = grabs
                .iter_mut()
                .find(|g| g.key == e.detail && g.modifiers == state);
            let Some(grab) = found else {
                return false;
            };
            let now = Instant::now();
            let id = grab.id;
            let before = grab.down.replace(now);
            update_holding(grabs);
            if before.is_none_or(|t| now - t > REPEATS_WITHIN) {
                push_event(UiEvent::Hotkey(id));
            }
            true
        }
        Event::KeyRelease(e) => {
            let found = grabs
                .iter_mut()
                .find(|g| g.key == e.detail && g.down.is_some());
            let ours = found.is_some_and(|grab| grab.down.take().is_some());
            update_holding(grabs);
            ours
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_survive_a_round_trip() {
        for text in CANDIDATES.into_iter().chain(["F9", "Shift+Super+5"]) {
            let shortcut = Shortcut::parse(text).unwrap();
            assert_eq!(shortcut.to_string(), text);
        }
        // As written by Voxrilo on Windows.
        assert_eq!(Shortcut::parse("win+5"), Shortcut::parse("Super+5"));
        assert_eq!(
            Shortcut::parse(" ctrl + ALT + d ").unwrap().to_string(),
            "Ctrl+Alt+D"
        );
    }

    #[test]
    fn unusable_shortcuts_are_refused() {
        for text in [
            "", "D", "Shift+D", "Ctrl", "Ctrl+Alt", "Ctrl+A+B", "Ctrl+F25", "Ctrl+Ž",
        ] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }

    #[test]
    fn pressed_keys_become_shortcuts() {
        let press = |symbol, ctrl, shift| {
            Shortcut::from_keys(number(symbol), ctrl, false, shift, false).map(|s| s.to_string())
        };
        assert_eq!(press(Keysym::d, true, false).unwrap(), "Ctrl+D");
        assert_eq!(press(Keysym::F5, false, true).unwrap(), "Shift+F5");
        assert_eq!(press(Keysym::d, false, true), None);
        assert_eq!(press(Keysym::Left, true, false), None);
        assert_eq!(press(Keysym::semicolon, true, false), None);
        assert!(is_modifier_key(number(Keysym::Control_L)));
        assert_eq!(number(Keysym::Escape), ESCAPE_KEY);
    }

    #[test]
    fn keys_have_the_symbols_and_triggers_of_the_desktop() {
        let shortcut = |text| Shortcut::parse(text).unwrap();
        assert_eq!(shortcut("Ctrl+D").symbol(), Keysym::d.raw());
        assert_eq!(shortcut("Ctrl+7").symbol(), Keysym::_7.raw());
        assert_eq!(shortcut("Ctrl+Space").symbol(), Keysym::space.raw());
        assert_eq!(shortcut("F12").symbol(), Keysym::F12.raw());
        assert_eq!(shortcut("Ctrl+Alt+Super+D").trigger(), "CTRL+ALT+LOGO+d");
        assert_eq!(shortcut("Shift+F9").trigger(), "SHIFT+F9");
        assert_eq!(shortcut("Ctrl+Space").trigger(), "CTRL+space");
    }
}
