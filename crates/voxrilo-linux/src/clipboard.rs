//! On X11 the clipboard belongs to the app that filled it, which hands the text
//! to others when they paste.

use crate::{
    desktop,
    display::display,
    error::{Error, Result},
    shell::Handle,
};
use std::{cell::RefCell, thread, time::Duration};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
            SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window,
            WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

struct Clipboard {
    /// Never shown; owns the clipboard.
    window: Window,
    /// What was copied, while it is on the clipboard.
    text: Option<String>,
}

thread_local! {
    static CLIPBOARD: RefCell<Option<Clipboard>> = const { RefCell::new(None) };
}

fn window() -> Result<Window> {
    if let Some(window) = CLIPBOARD.with_borrow(|c| c.as_ref().map(|c| c.window)) {
        return Ok(window);
    }
    let display = display()?;
    let window = display.conn.generate_id()?;
    display.conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        display.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )?;
    CLIPBOARD.set(Some(Clipboard { window, text: None }));
    Ok(window)
}

pub fn copy_text(_: Handle, text: &str) -> Result<()> {
    put(text)
}

pub(crate) fn put(text: &str) -> Result<()> {
    if desktop::set_plasma_clipboard(text) {
        return Ok(());
    }
    let window = window()?;
    let display = display()?;
    let clipboard = display.atoms.CLIPBOARD;
    display
        .conn
        .set_selection_owner(window, clipboard, x11rb::CURRENT_TIME)?;
    let owner = display.conn.get_selection_owner(clipboard)?.reply()?.owner;
    if owner != window {
        return Err(Error::new("another app keeps the clipboard"));
    }
    CLIPBOARD.with_borrow_mut(|c| {
        if let Some(c) = c {
            c.text = Some(text.to_owned());
        }
    });
    Ok(())
}

/// Asks for the text on the clipboard. It arrives in `window` as an event.
pub(crate) fn request_text(window: Window) -> Result<()> {
    let display = display()?;
    let atoms = &display.atoms;
    display.conn.convert_selection(
        window,
        atoms.CLIPBOARD,
        atoms.UTF8_STRING,
        atoms.VOXRILO_PASTE,
        x11rb::CURRENT_TIME,
    )?;
    Ok(())
}

/// Collects what `request_text` asked for.
pub(crate) fn take_text(window: Window) -> Option<String> {
    let display = display().ok()?;
    let atoms = &display.atoms;
    let (name, kind) = (atoms.VOXRILO_PASTE, AtomEnum::ANY);
    let reply = display
        .conn
        .get_property(true, window, name, kind, 0, 1 << 20)
        .ok()?
        .reply()
        .ok()?;
    // Long texts arrive in parts under another type, which is not supported.
    (reply.type_ == atoms.UTF8_STRING).then(|| String::from_utf8_lossy(&reply.value).into_owned())
}

pub(crate) fn on_event(event: &Event) -> bool {
    match event {
        Event::SelectionRequest(e) => {
            if let Err(e) = answer(e) {
                eprintln!("clipboard: {e}");
            }
            true
        }
        Event::SelectionClear(_) => {
            CLIPBOARD.with_borrow_mut(|c| {
                if let Some(c) = c {
                    c.text = None;
                }
            });
            true
        }
        _ => false,
    }
}

fn answer(request: &SelectionRequestEvent) -> Result<()> {
    let display = display()?;
    let (conn, atoms) = (&display.conn, &display.atoms);
    let text = CLIPBOARD.with_borrow(|c| c.as_ref()?.text.clone());
    // Very old apps name no property.
    let property = match request.property {
        x11rb::NONE => request.target,
        property => property,
    };
    let forms: [Atom; 4] = [
        atoms.UTF8_STRING,
        atoms.text_plain_utf8,
        atoms.text_plain,
        AtomEnum::STRING.into(),
    ];
    let given = match text {
        Some(_) if request.target == atoms.TARGETS => {
            let all: Vec<Atom> = [atoms.TARGETS].into_iter().chain(forms).collect();
            let kind = AtomEnum::ATOM;
            conn.change_property32(PropMode::REPLACE, request.requestor, property, kind, &all)?;
            true
        }
        Some(text) if forms.contains(&request.target) => {
            conn.change_property8(
                PropMode::REPLACE,
                request.requestor,
                property,
                request.target,
                text.as_bytes(),
            )?;
            true
        }
        _ => false,
    };
    let reply = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: request.time,
        requestor: request.requestor,
        selection: request.selection,
        target: request.target,
        property: if given { property } else { x11rb::NONE },
    };
    conn.send_event(false, request.requestor, EventMask::NO_EVENT, reply)?;
    display.flush()
}

/// Whether something copied from Voxrilo would be lost by quitting now.
pub(crate) fn hand_over() {
    let owned =
        CLIPBOARD.with_borrow(|c| c.as_ref().filter(|c| c.text.is_some()).map(|c| c.window));
    let (Some(window), Ok(display)) = (owned, display()) else {
        return;
    };
    // Clipboard managers keep a copy if they are asked to.
    let saved = || -> Result<()> {
        let conn = &display.conn;
        let manager = conn.intern_atom(false, b"CLIPBOARD_MANAGER")?.reply()?.atom;
        let save = conn.intern_atom(false, b"SAVE_TARGETS")?.reply()?.atom;
        if conn.get_selection_owner(manager)?.reply()?.owner == x11rb::NONE {
            return Ok(());
        }
        let property = display.atoms.VOXRILO_PASTE;
        conn.convert_selection(window, manager, save, property, x11rb::CURRENT_TIME)?;
        conn.flush()?;
        for _ in 0..50 {
            while let Some(event) = conn.poll_for_event()? {
                match event {
                    Event::SelectionNotify(e) if e.selection == manager => return Ok(()),
                    event => {
                        on_event(&event);
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    };
    if let Err(e) = saved() {
        eprintln!("clipboard: {e}");
    }
}
