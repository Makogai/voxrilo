//! Finds the focused text field through AT-SPI, the interface that screen
//! readers use. Only its identity and role are asked for, never its content.

use crate::{error::Result, hotkey, target::Field};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, MessageIterator, connection::Builder, fdo::DBusProxy},
    message::Type,
    names::BusName,
    zvariant::{OwnedObjectPath, Structure, Value},
};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const PASSWORD_TEXT: u32 = 40;
/// Roles that take no text unless they are marked as editable: calendar, check
/// boxes, column header, desktop icon and frame, icon, image, list, menus, tabs,
/// progress bar, buttons, scroll bar, slider, status bar, tool bar, tree, link
/// and web page. Table cells are missing, since spreadsheets take text in them.
const NEVER_TEXT: [u32; 30] = [
    5, 7, 8, 10, 13, 14, 26, 27, 31, 32, 33, 34, 35, 37, 38, 41, 42, 43, 44, 45, 48, 51, 54, 62,
    63, 65, 66, 88, 91, 95,
];
const ACTIVE: u32 = 1;
const EDITABLE: u32 = 7;
const FOCUSED: u32 = 12;
/// For one answer of an app, and for a whole search.
const PATIENCE: Duration = Duration::from_millis(500);
const SEARCH_LIMIT: Duration = Duration::from_millis(800);
/// How long the focus may take to return after our shortcut was pressed.
const RETURNS_WITHIN: Duration = Duration::from_millis(200);

/// An element of an app: its address on the bus and its path there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Element {
    app: String,
    path: OwnedObjectPath,
}

#[derive(Debug, Default)]
struct Seen {
    /// The last element that said it has the focus.
    focused: Option<Element>,
    /// The app whose window was last activated, and its process.
    active: Option<(String, u32)>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// Whether apps were asked to describe themselves only because of us.
static SWITCHED_ON: AtomicBool = AtomicBool::new(false);

fn seen<T>(action: impl FnOnce(&mut Seen) -> T) -> T {
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    action(seen.get_or_insert_default())
}

/// The process of the active window, or 0 if it does not describe itself.
pub(crate) fn active_process() -> u32 {
    seen(|s| s.active.as_ref().map_or(0, |(_, process)| *process))
}

/// Follows the focus from now on.
pub(crate) fn start() {
    let started = thread::Builder::new()
        .name("voxrilo-access".into())
        .spawn(|| {
            if let Err(e) = follow() {
                eprintln!("accessibility: {e}");
            }
        });
    if let Err(e) = started {
        eprintln!("accessibility: {e}");
    }
}

pub(crate) fn stop() {
    if SWITCHED_ON.swap(false, Ordering::Relaxed)
        && let Ok(session) = Connection::session()
    {
        let _ = switch(&session, false);
    }
}

/// Many apps only describe their fields while this is on.
fn switch(session: &Connection, on: bool) -> zbus::Result<()> {
    let args = ("org.a11y.Status", "IsEnabled", Value::from(on));
    let bus = Some("org.a11y.Bus");
    let properties = Some("org.freedesktop.DBus.Properties");
    session.call_method(bus, "/org/a11y/bus", properties, "Set", &args)?;
    Ok(())
}

fn connect() -> Result<Connection> {
    let session = Connection::session()?;
    let bus = Some("org.a11y.Bus");
    let reply = session.call_method(bus, "/org/a11y/bus", bus, "GetAddress", &())?;
    let address: String = reply.body().deserialize()?;
    let builder = Builder::address(address.as_str())?;
    Ok(builder.method_timeout(PATIENCE).build()?)
}

fn follow() -> Result<()> {
    let session = Connection::session()?;
    let reply = session.call_method(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.a11y.Status", "IsEnabled"),
    )?;
    let on = matches!(reply.body().deserialize::<Value>()?, Value::Bool(true));
    if !on && switch(&session, true).is_ok() {
        SWITCHED_ON.store(true, Ordering::Relaxed);
    }
    let conn = connect()?;
    let bus = DBusProxy::new(&conn)?;
    let messages = MessageIterator::from(&conn);
    for rule in [
        "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged',arg0='focused'",
        "type='signal',interface='org.a11y.atspi.Event.Window',member='Activate'",
        "type='signal',interface='org.a11y.atspi.Event.Window',member='Deactivate'",
    ] {
        bus.add_match_rule(rule.try_into()?)?;
    }
    for event in [
        "object:state-changed:focused",
        "window:activate",
        "window:deactivate",
    ] {
        let path = "/org/a11y/atspi/registry";
        let bus = Some(REGISTRY);
        let short = conn.call_method(bus, path, bus, "RegisterEvent", &event);
        if short.is_err() {
            // The form of newer versions.
            let none: &[&str] = &[];
            let args = (event, none, "");
            conn.call_method(bus, path, bus, "RegisterEvent", &args)?;
        }
    }
    for message in messages {
        let message = message?;
        if message.message_type() != Type::Signal {
            continue;
        }
        let header = message.header();
        let (Some(member), Some(app), Some(path)) =
            (header.member(), header.sender(), header.path())
        else {
            continue;
        };
        let element = Element {
            app: app.to_string(),
            path: path.to_owned().into(),
        };
        match member.as_str() {
            "StateChanged" => {
                let body = message.body();
                let parts = body.deserialize::<Structure>();
                let on = parts
                    .is_ok_and(|p| matches!(p.fields().get(1), Some(Value::I32(on)) if *on == 1));
                seen(|s| {
                    if on {
                        s.focused = Some(element);
                    } else if s.focused.as_ref() == Some(&element) && !hotkey::is_holding() {
                        s.focused = None;
                    }
                });
            }
            "Activate" => {
                let process = process_of(&conn, &element.app);
                seen(|s| s.active = Some((element.app, process)));
            }
            "Deactivate" => seen(|s| {
                if s.active
                    .as_ref()
                    .is_some_and(|(app, _)| *app == element.app)
                {
                    s.active = None;
                }
            }),
            _ => {}
        }
    }
    Ok(())
}

fn process_of(conn: &Connection, app: &str) -> u32 {
    let process = || {
        let bus = DBusProxy::new(conn).ok()?;
        let name = BusName::try_from(app).ok()?;
        bus.get_connection_unix_process_id(name).ok()
    };
    process().unwrap_or(0)
}

/// Asks apps about their elements.
#[derive(Default)]
pub(crate) struct Apps(Option<Connection>);

impl Apps {
    /// `process` owns the active window, or is 0 if that is not known.
    pub fn focused_field(&mut self, process: u32) -> Option<Field> {
        if self.0.as_ref().is_none_or(Connection::is_closed) {
            self.0 = connect().ok();
        }
        let conn = self.0.as_ref()?;
        let until = Instant::now() + RETURNS_WITHIN;
        loop {
            let known = seen(|s| s.focused.clone());
            if let Some(field) = known.and_then(|e| check(conn, &e, process)) {
                return Some(field);
            }
            match search(conn, process) {
                Found::Field(field) => return Some(field),
                Found::NoFocus if Instant::now() < until => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => return None,
            }
        }
    }
}

enum Found {
    Field(Field),
    /// The app describes itself, but nothing in it has the focus right now.
    NoFocus,
    Nothing,
}

/// Describes an element if it really has the focus, in the active window.
fn check(conn: &Connection, element: &Element, process: u32) -> Option<Field> {
    let focused = has(state(conn, element)?, FOCUSED);
    // Sandboxed apps know themselves under another process number, so the state
    // of the window counts as well.
    let same = process != 0 && process_of(conn, &element.app) == process;
    let sure = if focused {
        same || in_active_window(conn, element)
    } else {
        // It had the focus when our shortcut took the keyboard.
        same && hotkey::is_holding()
    };
    if !sure {
        return None;
    }
    describe(conn, element)
}

fn describe(conn: &Connection, element: &Element) -> Option<Field> {
    let role: u32 = ask(conn, element, "GetRole")?;
    let mut hasher = DefaultHasher::new();
    element.hash(&mut hasher);
    let id = hasher.finish();
    Some(Field {
        id: vec![id as i32, (id >> 32) as i32],
        is_password: role == PASSWORD_TEXT,
        takes_text: !NEVER_TEXT.contains(&role)
            || state(conn, element).is_none_or(|s| has(s, EDITABLE)),
    })
}

fn in_active_window(conn: &Connection, element: &Element) -> bool {
    let mut element = element.clone();
    // Deeper than any app; stops circles.
    for _ in 0..100 {
        if state(conn, &element).is_some_and(|s| has(s, ACTIVE)) {
            return true;
        }
        let Some(parent) = parent(conn, &element) else {
            return false;
        };
        element = parent;
    }
    false
}

/// For apps that had the focus before Voxrilo started: looks through the active
/// app, level by level.
fn search(conn: &Connection, process: u32) -> Found {
    let until = Instant::now() + SEARCH_LIMIT;
    let Ok(path) = ROOT.try_into() else {
        return Found::Nothing;
    };
    let root = Element {
        app: REGISTRY.into(),
        path,
    };
    let apps = children(conn, &root);
    let ours = |app: &&Element| process != 0 && process_of(conn, &app.app) == process;
    let mut queue = VecDeque::new();
    if let Some(app) = apps.iter().find(ours) {
        queue.extend(children(conn, app));
    } else {
        let windows = apps.iter().flat_map(|app| children(conn, app));
        queue.extend(windows.filter(|w| state(conn, w).is_some_and(|s| has(s, ACTIVE))));
    }
    // A window with the focus is no field. Window managers have such windows.
    let windows = queue.len();
    if windows == 0 {
        return Found::Nothing;
    }
    let mut looked = 0;
    while let Some(element) = queue.pop_front() {
        if Instant::now() > until {
            return Found::Nothing;
        }
        looked += 1;
        // The innermost focused element is the field.
        if looked > windows && state(conn, &element).is_some_and(|s| has(s, FOCUSED)) {
            let inner = children(conn, &element)
                .into_iter()
                .find(|c| state(conn, c).is_some_and(|s| has(s, FOCUSED)));
            let field = describe(conn, &inner.unwrap_or(element));
            return field.map_or(Found::Nothing, Found::Field);
        }
        queue.extend(children(conn, &element));
    }
    Found::NoFocus
}

fn ask<T>(conn: &Connection, element: &Element, question: &str) -> Option<T>
where
    T: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    let app = Some(element.app.as_str());
    let reply = conn
        .call_method(app, &element.path, Some(ACCESSIBLE), question, &())
        .ok()?;
    reply.body().deserialize().ok()
}

fn state(conn: &Connection, element: &Element) -> Option<u64> {
    let words: Vec<u32> = ask(conn, element, "GetState")?;
    let word = |i: usize| u64::from(words.get(i).copied().unwrap_or(0));
    Some(word(0) | word(1) << 32)
}

fn has(state: u64, flag: u32) -> bool {
    state >> flag & 1 == 1
}

fn children(conn: &Connection, element: &Element) -> Vec<Element> {
    ask::<Vec<(String, OwnedObjectPath)>>(conn, element, "GetChildren")
        .unwrap_or_default()
        .into_iter()
        .filter_map(existing)
        .collect()
}

fn parent(conn: &Connection, element: &Element) -> Option<Element> {
    let reply = conn
        .call_method(
            Some(element.app.as_str()),
            &element.path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(ACCESSIBLE, "Parent"),
        )
        .ok()?;
    let body = reply.body();
    let value: Value = body.deserialize().ok()?;
    let parent: (String, OwnedObjectPath) = Structure::try_from(value).ok()?.try_into().ok()?;
    existing(parent)
}

fn existing((app, path): (String, OwnedObjectPath)) -> Option<Element> {
    (!app.is_empty() && !path.ends_with("/null")).then_some(Element { app, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_elements_are_left_out() {
        let element = |app: &str, path: &str| existing((app.into(), path.try_into().unwrap()));
        assert!(element(":1.5", "/org/a11y/atspi/accessible/1").is_some());
        assert!(element(":1.5", "/org/a11y/atspi/null").is_none());
        assert!(element("", "/org/a11y/atspi/accessible/1").is_none());
    }
}
