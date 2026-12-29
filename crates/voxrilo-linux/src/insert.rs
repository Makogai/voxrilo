//! Types text into the focused field as key presses, just as the keyboard would.

use crate::{
    display::display,
    error::Result,
    keys::{Keymap, symbol_of},
    panel, portal,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        xkb::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, Keycode},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};
use xkeysym::Keysym;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    /// Nothing was typed.
    Blocked,
    /// Only the start was accepted, so offering the text again could duplicate it.
    Partial,
}

/// Apps look up the meaning of a key when they get to it, which can take a
/// while. Lent keys keep theirs for this long after the last use.
const LEND_FOR: Duration = Duration::from_secs(3);
/// Between lending keys out again for other characters.
const HAND_OVER: Duration = Duration::from_millis(250);

/// Whether Ctrl, Alt, Shift or Super is down. Typing then would trigger commands
/// in the target instead of inserting text.
pub fn modifiers_down() -> bool {
    if crate::on_wayland() {
        // Only the state of our own shortcut is known here.
        return portal::shortcut_is_held();
    }
    // Shift, Control, Alt, Super and AltGr, without the locks.
    const HELD: u16 = 1 | 1 << 2 | 1 << 3 | 1 << 6 | 1 << 7;
    let mask = || {
        let display = display().ok()?;
        let reply = display
            .conn
            .query_pointer(display.root)
            .ok()?
            .reply()
            .ok()?;
        Some(u16::from(reply.mask))
    };
    mask().is_some_and(|m| m & HELD != 0)
}

/// X11 lets every app type. On Wayland the desktop asks the user by itself.
pub fn typing_allowed() -> bool {
    true
}

/// Never needed; see `typing_allowed`.
pub fn ask_to_allow_typing() {}

/// Types `text` into the focused control, replacing any selection just as the
/// keyboard would.
pub fn type_text(text: &str) -> std::result::Result<(), InsertError> {
    // Control characters are commands (Enter sends, Tab moves), never text.
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() || panel::insert(&text) {
        return Ok(());
    }
    if crate::on_wayland() {
        return portal::type_text(&text);
    }
    TYPIST.with_borrow_mut(|typist| {
        if typist.is_none() {
            *typist = Typist::new().inspect_err(|e| eprintln!("typing: {e}")).ok();
        }
        let Some(ready) = typist else {
            return Err(InsertError::Blocked);
        };
        let mut typed = false;
        ready.type_text(&text, &mut typed).map_err(|e| {
            eprintln!("typing: {e}");
            if typed {
                InsertError::Partial
            } else {
                InsertError::Blocked
            }
        })
    })
}

/// Gives borrowed keys back once nobody needs them. Returns when to come back.
pub(crate) fn tidy_up(now: Instant) -> Option<Instant> {
    let due = TYPIST.with_borrow(|typist| {
        let typist = typist.as_ref()?;
        (!typist.lent.is_empty()).then(|| typist.last_use + LEND_FOR)
    })?;
    if due > now {
        return Some(due);
    }
    TYPIST.set(None);
    None
}

/// Before quitting.
pub(crate) fn restore_keyboard() {
    let last_use = TYPIST.with_borrow(|typist| {
        let typist = typist.as_ref().filter(|t| !t.lent.is_empty())?;
        Some(typist.last_use)
    });
    if let Some(last_use) = last_use {
        // Apps still have to read what was typed last.
        thread::sleep(Duration::from_millis(500).saturating_sub(last_use.elapsed()));
    }
    TYPIST.set(None);
}

thread_local! {
    static TYPIST: RefCell<Option<Typist>> = const { RefCell::new(None) };
}

/// Presses keys through the test extension of X. Characters that are not on the
/// keyboard are put on unused keys for a moment.
struct Typist {
    conn: RustConnection,
    root: u32,
    map: Keymap,
    /// Unused keys, and which of them have a character now.
    spare: Vec<Keycode>,
    lent: Vec<Keycode>,
    /// The key for a character, and whether it needs Shift.
    extra: HashMap<char, (Keycode, bool)>,
    last_use: Instant,
}

impl Typist {
    fn new() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        conn.prefetch_extension_information(xkb::X11_EXTENSION_NAME)?;
        conn.xtest_get_version(2, 2)?.reply()?;
        conn.xkb_use_extension(1, 0)?.reply()?;
        let map = Keymap::load(&conn)?;
        Ok(Self {
            root: conn.setup().roots[screen].root,
            spare: map.spare(),
            map,
            conn,
            lent: Vec::new(),
            extra: HashMap::new(),
            last_use: Instant::now(),
        })
    }

    fn type_text(&mut self, text: &str, typed: &mut bool) -> Result<()> {
        let keyboard = xkb::ID::USE_CORE_KBD.into();
        let state = self.conn.xkb_get_state(keyboard)?.reply()?;
        let group = usize::from(u8::from(state.group));
        let caps_lock = u16::from(state.locked_mods) & 1 << 1 != 0;
        let caps_key = self.map.key_with(Keysym::Caps_Lock.raw());
        let shift_key = self
            .map
            .key_with(Keysym::Shift_L.raw())
            .ok_or_else(|| crate::Error::new("this keyboard has no Shift key"))?;

        let mut rest: Vec<char> = text.chars().collect();
        if caps_lock && let Some(key) = caps_key {
            self.tap(key)?;
        }
        let mut result = Ok(());
        while !rest.is_empty() {
            let (count, keys) = self.plan(&rest, group);
            if count == 0 {
                result = Err(crate::Error::new("this keyboard has no unused keys"));
                break;
            }
            self.lend(&keys)?;
            for character in rest.drain(..count) {
                let known = self.extra.get(&character).copied();
                // `plan` made sure that there is one.
                let Some((key, shift)) = known.or_else(|| self.on_keyboard(character, group))
                else {
                    continue;
                };
                if shift {
                    self.key(shift_key, true)?;
                }
                self.tap(key)?;
                if shift {
                    self.key(shift_key, false)?;
                }
                *typed = true;
            }
            self.conn.flush()?;
        }
        if caps_lock && let Some(key) = caps_key {
            self.tap(key)?;
        }
        // Everything has arrived at the server after this.
        self.conn.sync()?;
        self.last_use = Instant::now();
        result
    }

    /// The core map covers two layouts. With more, every character is lent.
    fn on_keyboard(&self, character: char, group: usize) -> Option<(Keycode, bool)> {
        (group < 2).then(|| self.map.typing(character, group))?
    }

    /// How many characters can be typed at once, and which need a key.
    fn plan(&self, text: &[char], group: usize) -> (usize, Vec<char>) {
        let mut missing: Vec<char> = Vec::new();
        for (i, character) in text.iter().enumerate() {
            if self.on_keyboard(*character, group).is_some() || missing.contains(character) {
                continue;
            }
            // Each key has room for two, with and without Shift.
            if missing.len() == self.spare.len() * 2 {
                return (i, missing);
            }
            missing.push(*character);
        }
        (text.len(), missing)
    }

    fn lend(&mut self, characters: &[char]) -> Result<()> {
        if characters.iter().all(|c| self.extra.contains_key(c)) {
            return Ok(());
        }
        let new = |c: &&char| !self.extra.contains_key(c);
        let mut wanted: Vec<char> = characters.iter().filter(new).copied().collect();
        let mut free: Vec<Keycode> = self.spare.clone();
        free.retain(|k| !self.lent.contains(k));
        if wanted.len() > free.len() * 2 {
            // Starts over, once the apps have read what was typed so far.
            self.conn.sync()?;
            thread::sleep(HAND_OVER.saturating_sub(self.last_use.elapsed()));
            self.extra.clear();
            self.lent.clear();
            free.clone_from(&self.spare);
            wanted = characters.to_vec();
        }
        for (pair, key) in wanted.chunks(2).zip(free) {
            let first = symbol_of(pair[0]);
            let second = pair.get(1).map_or(first, |c| symbol_of(*c));
            self.assign(key, first, second)?;
            self.lent.push(key);
            for (i, character) in pair.iter().enumerate() {
                self.extra.insert(*character, (key, i == 1));
            }
        }
        self.conn.sync()?;
        self.last_use = Instant::now();
        Ok(())
    }

    fn assign(&self, key: Keycode, first: u32, second: u32) -> Result<()> {
        // The same in both layouts, so that the current one does not matter.
        let per_key = self.map.per_key().clamp(2, 4);
        let symbols: Vec<u32> = [first, second, first, second][..per_key].to_vec();
        self.conn
            .change_keyboard_mapping(1, key, per_key as u8, &symbols)?;
        Ok(())
    }

    fn tap(&self, key: Keycode) -> Result<()> {
        self.key(key, true)?;
        self.key(key, false)
    }

    fn key(&self, key: Keycode, down: bool) -> Result<()> {
        let kind = if down {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        self.conn
            .xtest_fake_input(kind, key, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
        Ok(())
    }
}

impl Drop for Typist {
    fn drop(&mut self) {
        for key in std::mem::take(&mut self.lent) {
            let _ = self.assign(key, 0, 0);
        }
        let _ = self.conn.sync();
    }
}
