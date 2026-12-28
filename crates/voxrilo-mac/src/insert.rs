use crate::typing_allowed;
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};
use std::{thread, time::Duration};

/// macOS cuts off the text of one key event after this many UTF-16 units.
const CHUNK: usize = 20;
/// Some apps lose events that arrive faster.
const BETWEEN_CHUNKS: Duration = Duration::from_millis(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    /// Nothing was typed.
    Blocked,
}

/// Whether Ctrl, Option, Shift or Cmd is down. Typing then would trigger
/// commands in the target instead of inserting text.
pub fn modifiers_down() -> bool {
    let keys = CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskShift
        | CGEventFlags::MaskCommand;
    CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState).intersects(keys)
}

/// Types `text` into the focused control as Unicode input, replacing any
/// selection just as the keyboard would.
pub fn type_text(text: &str) -> Result<(), InsertError> {
    if !typing_allowed() {
        return Err(InsertError::Blocked);
    }
    // All events first, so that a failure cannot leave half a text behind.
    let source = CGEventSource::new(CGEventSourceStateID::Private);
    let mut events = Vec::new();
    for chunk in chunks(text) {
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(source.as_deref(), 0, down)
                .ok_or(InsertError::Blocked)?;
            // SAFETY: the pointer and length describe `chunk`, which is copied.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    Some(&event),
                    chunk.len() as _,
                    chunk.as_ptr(),
                );
            }
            CGEvent::set_flags(Some(&event), CGEventFlags::empty());
            events.push(event);
        }
    }
    for (i, pair) in events.chunks(2).enumerate() {
        if i > 0 {
            thread::sleep(BETWEEN_CHUNKS);
        }
        for event in pair {
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
        }
    }
    Ok(())
}

/// Pieces that fit into one event and never split a character.
fn chunks(text: &str) -> Vec<Vec<u16>> {
    let mut all: Vec<Vec<u16>> = Vec::new();
    // Control characters are commands (Return sends, Tab moves), never text.
    for c in text.chars().filter(|c| !c.is_control()) {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        match all.last_mut() {
            Some(last) if last.len() + units.len() <= CHUNK => last.extend_from_slice(units),
            _ => all.push(units.to_vec()),
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_between_characters() {
        let text = "a😀č".repeat(30);
        let parts = chunks(&text);
        assert!(parts.iter().all(|p| p.len() <= CHUNK));
        assert!(parts.iter().all(|p| String::from_utf16(p).is_ok()));
        assert_eq!(String::from_utf16(&parts.concat()).unwrap(), text);
    }

    #[test]
    fn return_and_tab_are_never_sent() {
        assert_eq!(chunks("a\r\n\tb\u{1b}").concat(), [97, 98]);
        assert!(chunks("\n").is_empty());
    }
}
