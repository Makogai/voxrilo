use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    /// Windows accepted none of the input.
    Blocked,
    /// Only the start was accepted, so offering the text again could duplicate it.
    Partial,
}

/// Windows lets every app type into others of the same rank.
pub fn typing_allowed() -> bool {
    true
}

/// Never needed; see `typing_allowed`.
pub fn ask_to_allow_typing() {}

/// Whether Ctrl, Alt, Shift or Win is down. Typing then would trigger commands
/// in the target instead of inserting text.
pub fn modifiers_down() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
        .into_iter()
        // SAFETY: no preconditions.
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

/// Types `text` into the focused control as Unicode input, replacing any
/// selection just as the keyboard would.
pub fn type_text(text: &str) -> Result<(), InsertError> {
    let events = key_events(text);
    if events.is_empty() {
        return Ok(());
    }
    // One call keeps the user's own keystrokes from landing between ours.
    // SAFETY: the size matches the element type.
    let sent = unsafe { SendInput(&events, size_of::<INPUT>() as i32) } as usize;
    match sent {
        0 => Err(InsertError::Blocked),
        n if n < events.len() => Err(InsertError::Partial),
        _ => Ok(()),
    }
}

fn key_events(text: &str) -> Vec<INPUT> {
    // Control characters are commands (Enter sends, Tab moves), never text.
    text.chars()
        .filter(|c| !c.is_control())
        .flat_map(|c| c.encode_utf16(&mut [0; 2]).to_vec())
        .flat_map(|unit| {
            [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|f| key(unit, f))
        })
        .collect()
}

fn key(unit: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(0),
        wScan: unit,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: 0,
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        // SAFETY: `key_events` only creates keyboard input.
        key_events(text)
            .iter()
            .step_by(2)
            .map(|i| unsafe { i.Anonymous.ki.wScan })
            .collect()
    }

    #[test]
    fn every_utf16_unit_is_pressed_and_released() {
        assert_eq!(key_events("čš").len(), 4);
        assert_eq!(units("a😀"), "a😀".encode_utf16().collect::<Vec<_>>());
    }

    #[test]
    fn enter_and_tab_are_never_sent() {
        assert_eq!(units("a\r\n\tb\u{1b}"), units("ab"));
    }
}
