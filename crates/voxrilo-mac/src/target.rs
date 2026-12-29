use crate::{main_thread, shell::Waker, typing_allowed};
use objc2_app_kit::{NSApplication, NSRunningApplication, NSTextView, NSWorkspace};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFHash, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
};
use objc2_core_graphics::{
    CGEvent, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use std::{
    ptr::{self, NonNull},
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

/// The app and window that had the keyboard focus.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    process: i32,
    window: i64,
    middle: CGPoint,
}

impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        // A window may move in the meantime.
        (self.process, self.window) == (other.process, other.window)
    }
}

impl Target {
    pub fn focused() -> Option<Self> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let process = app.processIdentifier();
        // An app without a window still counts. Number 0 is never used.
        // For such an app, and for the desktop, the mouse tells the display.
        let (window, middle) = front_window(process).unwrap_or_else(|| (0, mouse()));
        Some(Self {
            process,
            window,
            middle,
        })
    }

    /// The middle of the window, or else the mouse, which tells the display.
    /// Counted from the top left of the main display.
    pub fn window(&self) -> CGPoint {
        self.middle
    }

    /// Whether both are places in the same window.
    pub fn shares_window(&self, other: &Self) -> bool {
        self == other
    }

    pub fn process(&self) -> i32 {
        self.process
    }
}

fn mouse() -> CGPoint {
    CGEvent::location(CGEvent::new(None).as_deref())
}

/// Number and middle of the frontmost ordinary window of an app. Neither needs
/// a permission.
fn front_window(process: i32) -> Option<(i64, CGPoint)> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let list = CGWindowListCopyWindowInfo(options, 0)?;
    // SAFETY: the documented content is dictionaries with string keys.
    let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
        unsafe { CFRetained::cast_unchecked(list) };
    // SAFETY: constants of the framework.
    let (owner, layer, id, bounds) = unsafe {
        (
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowNumber,
            kCGWindowBounds,
        )
    };
    list.iter().find_map(|window| {
        let number = |key: &CFString| window.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
        if number(owner) != Some(process.into()) || number(layer) != Some(0) {
            return None;
        }
        let bounds = window.get(bounds)?.downcast::<CFDictionary>().ok()?;
        let mut area = CGRect::ZERO;
        // SAFETY: a dictionary in the documented form, and a valid pointer.
        unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut area) };
        let middle = CGPoint {
            x: area.origin.x + area.size.width / 2.0,
            y: area.origin.y + area.size.height / 2.0,
        };
        Some((number(id)?, middle))
    })
}

/// macOS has no apps that outrank ours. Fields that refuse input are password
/// fields, which are recognized as such.
pub fn is_elevated_above_us(_process: i32) -> bool {
    false
}

/// What the Accessibility interface reports about the focused field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Identifies the element while it exists; empty if the app gives none.
    pub id: Vec<i32>,
    pub is_password: bool,
    /// False only if typed text would certainly vanish.
    pub takes_text: bool,
}

/// Asks about the focused field on its own thread. The question goes to the
/// target app, which may answer slowly or never.
pub struct FieldWatcher {
    requests: Sender<u64>,
    answers: Sender<(u64, Option<Field>)>,
    replies: Receiver<(u64, Option<Field>)>,
    waker: Waker,
}

impl FieldWatcher {
    /// `waker` is poked whenever a reply can be read.
    pub fn new(waker: Waker) -> std::io::Result<Self> {
        let (requests, incoming) = channel::<u64>();
        let (answers, replies) = channel();
        let outgoing = answers.clone();
        thread::Builder::new()
            .name("voxrilo-focus".into())
            .spawn(move || {
                for ticket in incoming {
                    if outgoing.send((ticket, focused_field())).is_err() {
                        return;
                    }
                    waker.wake();
                }
            })?;
        Ok(Self {
            requests,
            answers,
            replies,
            waker,
        })
    }

    /// The reply carries the same ticket.
    pub fn ask(&self, ticket: u64) {
        let app = NSApplication::sharedApplication(main_thread());
        if app.isActive()
            && let Some(window) = app.keyWindow()
        {
            // Our own window, which must be read on this thread.
            let text = window
                .firstResponder()
                .and_then(|r| r.downcast::<NSTextView>().ok());
            let field = text.map(|view| Field {
                id: identity(std::process::id() as i32, ptr::from_ref(&*view).addr()),
                is_password: false,
                takes_text: true,
            });
            // Fails only while the app is quitting.
            let _ = self.answers.send((ticket, field));
            self.waker.wake();
            return;
        }
        let _ = self.requests.send(ticket);
    }

    pub fn reply(&self) -> Option<(u64, Option<Field>)> {
        self.replies.try_recv().ok()
    }
}

fn identity(process: i32, element: usize) -> Vec<i32> {
    vec![process, element as i32, (element >> 32) as i32]
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementSetMessagingTimeout(element: *const CFType, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: *const CFType,
        name: *const CFString,
        value: *mut *mut CFType,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: *const CFType,
        name: *const CFString,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementGetPid(element: *const CFType, process: *mut i32) -> i32;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

fn attribute(element: &CFType, name: &'static str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_static_str(name);
    let mut value = ptr::null_mut();
    // SAFETY: valid arguments; the caller owns the returned value.
    unsafe {
        AXUIElementCopyAttributeValue(element, &raw const *name, &mut value);
        NonNull::new(value).map(|v| CFRetained::from_raw(v))
    }
}

fn is_settable(element: &CFType, name: &'static str) -> bool {
    let name = CFString::from_static_str(name);
    let mut settable = 0;
    // SAFETY: valid arguments. A failure leaves the answer at no.
    unsafe { AXUIElementIsAttributeSettable(element, &raw const *name, &mut settable) };
    settable != 0
}

fn process_of(element: &CFType) -> i32 {
    let mut process = 0;
    // SAFETY: a valid element and pointer.
    unsafe { AXUIElementGetPid(element, &mut process) };
    process
}

/// What an element does with typed text, going by its role.
#[derive(Debug, PartialEq, Eq)]
enum Typing {
    Takes,
    /// Shows something, which some apps let the user edit in place.
    IfEditable,
    Never,
    Unknown,
}

fn typing_into(role: &str) -> Typing {
    match role {
        "AXTextField" | "AXTextArea" | "AXComboBox" => Typing::Takes,
        "AXWebArea" | "AXImage" | "AXLink" | "AXList" | "AXOutline" | "AXBrowser"
        | "AXStaticText" | "AXHeading" => Typing::IfEditable,
        "AXButton"
        | "AXCheckBox"
        | "AXRadioButton"
        | "AXRadioGroup"
        | "AXPopUpButton"
        | "AXSlider"
        | "AXToolbar"
        | "AXDisclosureTriangle"
        | "AXScrollBar"
        | "AXTabGroup" => Typing::Never,
        role if role.starts_with("AXMenu") => Typing::Never,
        _ => Typing::Unknown,
    }
}

/// Finder describes the few text fields it has. The rest of it, such as the
/// desktop, takes no text. Neither do the tips that macOS shows on the desktop,
/// which belong to another process while Finder stays in front.
fn is_finder(process: i32) -> bool {
    let focused = NSRunningApplication::runningApplicationWithProcessIdentifier(process);
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    [focused, front]
        .into_iter()
        .flatten()
        .filter_map(|app| app.bundleIdentifier())
        .any(|id| ["com.apple.finder", "com.apple.WindowManager"].contains(&&*id.to_string()))
}

fn takes_text(element: &CFType, process: i32) -> bool {
    let role = attribute(element, "AXRole")
        .and_then(|v| v.downcast::<CFString>().ok())
        .map(|v| v.to_string());
    match typing_into(role.as_deref().unwrap_or_default()) {
        Typing::Takes => true,
        Typing::IfEditable => {
            is_settable(element, "AXValue") || is_settable(element, "AXSelectedText")
        }
        Typing::Never => false,
        Typing::Unknown => !is_finder(process),
    }
}

fn focused_field() -> Option<Field> {
    if !typing_allowed() {
        return None;
    }
    // Password fields turn this on in every app, also in browsers that do not
    // describe their content.
    // SAFETY: no preconditions.
    let secure = unsafe { IsSecureEventInputEnabled() != 0 };
    // SAFETY: returns an object that we own.
    let system = unsafe { CFRetained::from_raw(NonNull::new(AXUIElementCreateSystemWide())?) };
    // SAFETY: a valid element. A hung app must not block the next session.
    unsafe { AXUIElementSetMessagingTimeout(&raw const *system, 1.0) };
    let Some(element) = attribute(&system, "AXFocusedUIElement") else {
        // The app does not say what is focused, so only its window identifies
        // the place. Whether it is a password field is known regardless.
        return Some(Field {
            id: Vec::new(),
            is_password: secure,
            takes_text: !attribute(&system, "AXFocusedApplication")
                .is_some_and(|app| is_finder(process_of(&app))),
        });
    };
    let marked_secure = attribute(&element, "AXSubrole")
        .and_then(|v| v.downcast::<CFString>().ok())
        .is_some_and(|v| v.to_string() == "AXSecureTextField");
    let process = process_of(&element);
    Some(Field {
        // The same element always has the same hash.
        id: identity(process, CFHash(Some(&element)) as usize),
        is_password: secure || marked_secure,
        takes_text: takes_text(&element, process),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_controls_refuse_text() {
        assert_eq!(typing_into("AXTextArea"), Typing::Takes);
        assert_eq!(typing_into("AXWebArea"), Typing::IfEditable);
        assert_eq!(typing_into("AXSlider"), Typing::Never);
        assert_eq!(typing_into("AXMenuItem"), Typing::Never);
        // Terminals and games often describe nothing but their window.
        for role in ["", "AXWindow", "AXGroup", "AXCell", "AXTable"] {
            assert_eq!(typing_into(role), Typing::Unknown);
        }
    }
}
