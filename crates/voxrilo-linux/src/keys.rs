//! What the keys of the keyboard mean, from the core keyboard map.

use crate::{display::display, error::Result};
use std::{cell::RefCell, rc::Rc};
use unicode_normalization::UnicodeNormalization;
use x11rb::{
    connection::Connection,
    protocol::xproto::{ConnectionExt as _, KeyButMask, KeyPressEvent, Keycode},
    rust_connection::RustConnection,
};
use xkeysym::Keysym;

const SHIFT: u16 = 1;
const LOCK: u16 = 1 << 1;
const NUM_LOCK: u16 = 1 << 4;
const ALT_GR: u16 = 1 << 7;

/// The symbols on every key, for each level and group.
#[derive(Debug, Clone)]
pub(crate) struct Keymap {
    first: Keycode,
    per_key: usize,
    symbols: Vec<u32>,
    modifiers: Vec<Keycode>,
}

thread_local! {
    static KEYMAP: RefCell<Option<Rc<Keymap>>> = const { RefCell::new(None) };
}

/// The current map of the main connection.
pub(crate) fn keymap() -> Result<Rc<Keymap>> {
    if let Some(map) = KEYMAP.with_borrow(Clone::clone) {
        return Ok(map);
    }
    let map = Rc::new(Keymap::load(&display()?.conn)?);
    KEYMAP.set(Some(Rc::clone(&map)));
    Ok(map)
}

/// Forgets the map after it changed.
pub(crate) fn reload() {
    KEYMAP.set(None);
}

impl Keymap {
    pub fn load(conn: &RustConnection) -> Result<Self> {
        let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn.get_keyboard_mapping(first, last - first + 1)?;
        let modifiers = conn.get_modifier_mapping()?;
        let (map, modifiers) = (map.reply()?, modifiers.reply()?);
        Ok(Self {
            first,
            per_key: map.keysyms_per_keycode.max(1).into(),
            symbols: map.keysyms,
            modifiers: modifiers.keycodes.into_iter().filter(|c| *c != 0).collect(),
        })
    }

    pub fn per_key(&self) -> usize {
        self.per_key
    }

    pub fn rows(&self) -> impl Iterator<Item = (Keycode, &[u32])> {
        (self.first..).zip(self.symbols.chunks(self.per_key))
    }

    fn row(&self, key: Keycode) -> &[u32] {
        let at = usize::from(key.saturating_sub(self.first)) * self.per_key;
        self.symbols.get(at..at + self.per_key).unwrap_or(&[])
    }

    /// Keys without any meaning, which can be lent one.
    pub fn spare(&self) -> Vec<Keycode> {
        self.rows()
            .filter(|(key, row)| row.iter().all(|s| *s == 0) && !self.modifiers.contains(key))
            .map(|(key, _)| key)
            .collect()
    }

    /// The key that has a symbol without Shift, in any layout.
    pub fn key_with(&self, symbol: u32) -> Option<Keycode> {
        let column = |column: usize| {
            self.rows()
                .find(|(_, row)| row.get(column) == Some(&symbol))
                .map(|(key, _)| key)
        };
        // Column 2 starts the second layout.
        column(0).or_else(|| column(2)).or_else(|| {
            let any = |(_, row): &(Keycode, &[u32])| row.contains(&symbol);
            self.rows().find(any).map(|(key, _)| key)
        })
    }

    /// The key and whether it needs Shift, to type a character in a layout.
    pub fn typing(&self, character: char, group: usize) -> Option<(Keycode, bool)> {
        [false, true].into_iter().find_map(|shift| {
            let column = group * 2 + usize::from(shift);
            let types = |(_, row): &(Keycode, &[u32])| {
                row.get(column)
                    .is_some_and(|s| !is_keypad(*s) && character_of(*s) == Some(character))
            };
            self.rows().find(types).map(|(key, _)| (key, shift))
        })
    }

    /// The meaning of a key while modifiers are down.
    fn symbol(&self, key: Keycode, state: u16) -> u32 {
        let row = self.row(key);
        let at = |column: usize| row.get(column).copied().unwrap_or(0);
        let group = usize::from(state >> 13 & 3).min(1);
        let shift = usize::from(state & SHIFT != 0);
        let levels = |group: usize| {
            let base = if state & ALT_GR != 0 {
                4 + group * 2
            } else {
                group * 2
            };
            let symbol = at(base + shift);
            if symbol == 0 { at(base) } else { symbol }
        };
        if state & NUM_LOCK != 0 && shift == 0 && is_keypad(at(1)) {
            return at(1);
        }
        let symbol = levels(group);
        if symbol == 0 { levels(0) } else { symbol }
    }
}

fn is_keypad(symbol: u32) -> bool {
    Keysym::new(symbol).is_keypad_key()
}

fn character_of(symbol: u32) -> Option<char> {
    Keysym::new(symbol).key_char().filter(|c| !c.is_control())
}

/// The symbol that stands for a character.
pub(crate) fn symbol_of(character: char) -> u32 {
    match u32::from(character) {
        c @ (0x20..=0x7E | 0xA0..=0xFF) => c,
        c => 0x0100_0000 | c,
    }
}

/// A key press, understood.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Press {
    pub symbol: Keysym,
    pub character: Option<char>,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

pub(crate) fn read(event: &KeyPressEvent) -> Option<Press> {
    let state = u16::from(event.state);
    let symbol = keymap().ok()?.symbol(event.detail, state);
    let mut character = character_of(symbol);
    if state & LOCK != 0
        && let Some(c) = character
        && c.is_alphabetic()
    {
        let mut other: Box<dyn Iterator<Item = char>> = if c.is_lowercase() {
            Box::new(c.to_uppercase())
        } else {
            Box::new(c.to_lowercase())
        };
        character = other.next();
    }
    let down = |mask: KeyButMask| state & u16::from(mask) != 0;
    Some(Press {
        symbol: Keysym::new(symbol),
        character,
        shift: down(KeyButMask::SHIFT),
        ctrl: down(KeyButMask::CONTROL),
        alt: down(KeyButMask::MOD1),
        win: down(KeyButMask::MOD4),
    })
}

/// Accents that wait for the letter they belong to.
#[derive(Debug, Default)]
pub(crate) struct DeadKeys(Option<char>);

impl DeadKeys {
    /// What a key press types. Empty while an accent waits.
    pub fn text(&mut self, press: &Press) -> String {
        if let Some(mark) = combining(press.symbol) {
            return match self.0.replace(mark) {
                // Twice the same accent types it by itself.
                Some(before) if before == mark => {
                    self.0 = None;
                    alone(mark).to_string()
                }
                _ => String::new(),
            };
        }
        let Some(character) = press.character else {
            // Shift and the like do not end the accent.
            return String::new();
        };
        match self.0.take() {
            None => character.to_string(),
            Some(mark) if character == ' ' => alone(mark).to_string(),
            Some(mark) => {
                let composed: String = [character, mark].into_iter().nfc().collect();
                if composed.chars().count() == 1 {
                    composed
                } else {
                    format!("{}{character}", alone(mark))
                }
            }
        }
    }
}

fn combining(symbol: Keysym) -> Option<char> {
    Some(match symbol {
        Keysym::dead_grave => '\u{300}',
        Keysym::dead_acute => '\u{301}',
        Keysym::dead_circumflex => '\u{302}',
        Keysym::dead_tilde => '\u{303}',
        Keysym::dead_macron => '\u{304}',
        Keysym::dead_breve => '\u{306}',
        Keysym::dead_abovedot => '\u{307}',
        Keysym::dead_diaeresis => '\u{308}',
        Keysym::dead_abovering => '\u{30A}',
        Keysym::dead_doubleacute => '\u{30B}',
        Keysym::dead_caron => '\u{30C}',
        Keysym::dead_belowdot => '\u{323}',
        Keysym::dead_cedilla => '\u{327}',
        Keysym::dead_ogonek => '\u{328}',
        _ => return None,
    })
}

fn alone(mark: char) -> char {
    match mark {
        '\u{300}' => '`',
        '\u{301}' => '´',
        '\u{302}' => '^',
        '\u{303}' => '~',
        '\u{304}' => '¯',
        '\u{306}' => '˘',
        '\u{307}' => '˙',
        '\u{308}' => '¨',
        '\u{30A}' => '°',
        '\u{30B}' => '˝',
        '\u{30C}' => 'ˇ',
        '\u{323}' => '.',
        '\u{327}' => '¸',
        _ => '˛',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two layouts of two levels, then AltGr. Key 9 has nothing.
    fn map() -> Keymap {
        let (cyrillic_ya, cyrillic_big_ya) = (0x6D1, 0x6F1);
        let (one, end) = (0xFFB1, 0xFF9C);
        Keymap {
            first: 8,
            per_key: 6,
            symbols: [
                [0x61, 0x41, cyrillic_ya, cyrillic_big_ya, 0x20AC, 0],
                [0; 6],
                [end, one, end, one, 0, 0],
                [0x1B9, 0x1A9, 0, 0, 0, 0],
            ]
            .concat(),
            modifiers: vec![],
        }
    }

    #[test]
    fn modifiers_choose_the_symbol() {
        let map = map();
        assert_eq!(map.symbol(8, 0), 0x61);
        assert_eq!(map.symbol(8, SHIFT), 0x41);
        assert_eq!(map.symbol(8, 1 << 13), 0x6D1);
        assert_eq!(map.symbol(8, ALT_GR), 0x20AC);
        assert_eq!(map.symbol(8, ALT_GR | SHIFT), 0x20AC);
        assert_eq!(map.symbol(10, 0), 0xFF9C);
        assert_eq!(map.symbol(10, NUM_LOCK), 0xFFB1);
        // A key that the second layout does not have.
        assert_eq!(map.symbol(11, 1 << 13), 0x1B9);
    }

    #[test]
    fn characters_are_found_on_the_current_layout_only() {
        let map = map();
        assert_eq!(map.typing('a', 0), Some((8, false)));
        assert_eq!(map.typing('A', 0), Some((8, true)));
        assert_eq!(map.typing('š', 0), Some((11, false)));
        assert_eq!(map.typing('a', 1), None);
        // Depends on Num Lock, so never used.
        assert_eq!(map.typing('1', 0), None);
        assert_eq!(map.spare(), [9]);
        assert_eq!(map.key_with(0x61), Some(8));
    }

    #[test]
    fn accents_join_the_next_letter() {
        let press = |symbol: Keysym| Press {
            symbol,
            character: character_of(symbol.raw()),
            shift: false,
            ctrl: false,
            alt: false,
            win: false,
        };
        let mut keys = DeadKeys::default();
        let mut type_all = |symbols: &[Keysym]| -> String {
            symbols.iter().map(|s| keys.text(&press(*s))).collect()
        };
        assert_eq!(type_all(&[Keysym::dead_caron, Keysym::c]), "č");
        assert_eq!(
            type_all(&[Keysym::dead_acute, Keysym::Shift_L, Keysym::E]),
            "É"
        );
        assert_eq!(type_all(&[Keysym::dead_acute, Keysym::space]), "´");
        assert_eq!(
            type_all(&[Keysym::dead_circumflex, Keysym::dead_circumflex]),
            "^"
        );
        assert_eq!(type_all(&[Keysym::dead_acute, Keysym::x, Keysym::x]), "´xx");
    }

    #[test]
    fn symbols_stand_for_their_character() {
        for c in ['a', 'ß', 'č', 'đ', 'Ж', '€', '…', '😀'] {
            assert_eq!(character_of(symbol_of(c)), Some(c));
        }
    }
}
