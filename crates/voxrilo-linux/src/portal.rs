//! Shortcuts and typing on Wayland, where apps may do neither by themselves.
//! The desktop asks the user, through the portals for global shortcuts and
//! remote control. Only the keyboard is asked for, never the screen.

use crate::{
    APP_ID, base_folder, data_folder,
    desktop::Details,
    error::{Error, Result},
    insert::InsertError,
    keys::symbol_of,
    shell::{Trouble, UiEvent, push_event},
};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const SESSION: &str = "org.freedesktop.portal.Session";
const KEYBOARD: u32 = 1;
/// Keeps the permission until the user takes it back.
const PERSISTENT: u32 = 2;

type Options<'a> = HashMap<&'a str, Value<'a>>;

/// What became of a request to the user.
enum Refusal {
    /// The desktop has no such portal.
    Missing(Error),
    Refused,
}

impl<E: Into<Error>> From<E> for Refusal {
    fn from(e: E) -> Self {
        Self::Missing(e.into())
    }
}

/// A connection the portals know as Voxrilo.
fn connect() -> Result<Connection> {
    let conn = Connection::session()?;
    let none = Options::new();
    // Newer portals want to know the name of apps outside a sandbox. Older ones
    // work it out by themselves.
    let _ = conn.call_method(
        Some(PORTAL),
        PATH,
        Some("org.freedesktop.host.portal.Registry"),
        "Register",
        &(APP_ID, none),
    );
    Ok(conn)
}

fn token() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("voxrilo{}_{number}", std::process::id())
}

/// Calls a method that answers later, and waits for the answer. `call` gets the
/// token to pass along.
fn request(
    conn: &Connection,
    call: impl FnOnce(&str) -> zbus::Result<zbus::Message>,
) -> std::result::Result<Details, Refusal> {
    let token = token();
    let name = conn.unique_name().map(|n| n.trim_start_matches(':'));
    let sender = name.unwrap_or_default().replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{token}");
    // Listens before asking, so that a quick answer is not missed.
    let answer = Proxy::new(conn, PORTAL, path, "org.freedesktop.portal.Request")?;
    let mut answers = answer.receive_signal("Response")?;
    call(&token)?;
    let answer = answers.next().ok_or(Refusal::Refused)?;
    let (code, details): (u32, Details) = answer.body().deserialize()?;
    if code == 0 {
        Ok(details)
    } else {
        Err(Refusal::Refused)
    }
}

fn create_session(
    conn: &Connection,
    portal: &str,
) -> std::result::Result<OwnedObjectPath, Refusal> {
    let session = token();
    let details = request(conn, |token| {
        let options = Options::from([
            ("handle_token", token.into()),
            ("session_handle_token", session.as_str().into()),
        ]);
        conn.call_method(
            Some(PORTAL),
            PATH,
            Some(portal),
            "CreateSession",
            &(options,),
        )
    })?;
    let handle = details
        .get("session_handle")
        .and_then(|h| h.downcast_ref::<String>().ok())
        .ok_or_else(|| Error::new("the desktop gave no session"))?;
    Ok(OwnedObjectPath::try_from(handle)?)
}

fn close(conn: &Connection, session: &OwnedObjectPath) {
    let _ = conn.call_method(Some(PORTAL), session, Some(SESSION), "Close", &());
}

// Typing

/// The permission to type, once it was given.
static TYPING: Mutex<Option<(Connection, OwnedObjectPath)>> = Mutex::new(None);

fn typing() -> std::sync::MutexGuard<'static, Option<(Connection, OwnedObjectPath)>> {
    TYPING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets the desktop recognize that the user has allowed this before.
fn permission_file() -> io::Result<PathBuf> {
    Ok(data_folder()?.join("typing-permission"))
}

/// Asks for the permission to type. The desktop remembers the answer.
pub(crate) fn prepare_typing() {
    let started =
        thread::Builder::new()
            .name("voxrilo-typing".into())
            .spawn(|| match allow_typing() {
                Ok(()) => {}
                Err(Refusal::Refused) => push_event(UiEvent::Trouble(Trouble::TypingRefused)),
                Err(Refusal::Missing(e)) => {
                    eprintln!("typing: {e}");
                    push_event(UiEvent::Trouble(Trouble::NoTyping));
                }
            });
    if let Err(e) = started {
        eprintln!("typing: {e}");
    }
}

fn allow_typing() -> std::result::Result<(), Refusal> {
    let conn = connect()?;
    let session = create_session(&conn, REMOTE)?;
    let before = permission_file()
        .ok()
        .and_then(|f| fs::read_to_string(f).ok());
    request(&conn, |token| {
        let mut options = Options::from([
            ("handle_token", token.into()),
            ("types", KEYBOARD.into()),
            ("persist_mode", PERSISTENT.into()),
        ]);
        if let Some(before) = &before {
            options.insert("restore_token", before.as_str().into());
        }
        let args = (&session, options);
        conn.call_method(Some(PORTAL), PATH, Some(REMOTE), "SelectDevices", &args)
    })?;
    let given = request(&conn, |token| {
        let options = Options::from([("handle_token", token.into())]);
        let args = (&session, "", options);
        conn.call_method(Some(PORTAL), PATH, Some(REMOTE), "Start", &args)
    })?;
    let devices = given
        .get("devices")
        .and_then(|d| d.downcast_ref::<u32>().ok());
    if devices.is_some_and(|d| d & KEYBOARD == 0) {
        close(&conn, &session);
        return Err(Refusal::Refused);
    }
    if let Some(token) = given
        .get("restore_token")
        .and_then(|t| t.downcast_ref::<String>().ok())
        && let Err(e) = remember(&token)
    {
        eprintln!("typing: {e}");
    }
    let watched = Proxy::new(&conn, PORTAL, &session, SESSION)?;
    let mut closed = watched.receive_signal("Closed")?;
    *typing() = Some((conn.clone(), session.clone()));
    // The user can take the permission back at any time.
    closed.next();
    *typing() = None;
    Err(Refusal::Refused)
}

fn remember(token: &str) -> io::Result<()> {
    let file = permission_file()?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    // Whoever has it could ask to type without a question.
    let mut options = fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    io::Write::write_all(&mut file, token.as_bytes())
}

pub(crate) fn type_text(text: &str) -> std::result::Result<(), InsertError> {
    let Some((conn, session)) = typing().clone() else {
        return Err(InsertError::Blocked);
    };
    let Ok(keyboard) = Proxy::new(&conn, PORTAL, PATH, REMOTE) else {
        return Err(InsertError::Blocked);
    };
    let mut typed = false;
    for character in text.chars() {
        for down in [1_u32, 0] {
            let symbol = symbol_of(character) as i32;
            let args = (&session, Options::new(), symbol, down);
            // Each answer is awaited, so an error is noticed at once.
            if keyboard.call_method("NotifyKeyboardKeysym", &args).is_err() {
                return Err(if typed {
                    InsertError::Partial
                } else {
                    InsertError::Blocked
                });
            }
            typed = true;
        }
    }
    Ok(())
}

// Shortcuts

#[derive(Default)]
struct Bound {
    id: i32,
    trigger: String,
    /// Presses count only while the app wants them.
    active: bool,
    /// Tells listeners apart; only the newest one counts.
    number: u32,
    session: Option<(Connection, OwnedObjectPath)>,
}

static BOUND: Mutex<Option<Bound>> = Mutex::new(None);
static HELD: AtomicBool = AtomicBool::new(false);

fn bound<T>(action: impl FnOnce(&mut Bound) -> T) -> T {
    let mut bound = BOUND.lock().unwrap_or_else(PoisonError::into_inner);
    action(bound.get_or_insert_default())
}

/// Asks the desktop to report a shortcut. The answer comes later, so problems
/// arrive as `UiEvent::Trouble`.
pub(crate) fn bind_shortcut(id: i32, trigger: &str) {
    let (number, old) = bound(|b| {
        b.active = true;
        b.id = id;
        if b.trigger == trigger {
            return (None, None);
        }
        b.trigger = trigger.to_owned();
        b.number += 1;
        (Some(b.number), b.session.take())
    });
    let Some(number) = number else { return };
    if let Some((conn, session)) = old {
        close(&conn, &session);
    }
    let trigger = trigger.to_owned();
    let started = thread::Builder::new()
        .name("voxrilo-shortcut".into())
        .spawn(move || {
            let result = listen(&trigger, number);
            let trouble = match result {
                Ok(()) => return,
                Err(Refusal::Refused) => Trouble::ShortcutRefused,
                Err(Refusal::Missing(e)) => {
                    eprintln!("shortcut: {e}");
                    Trouble::NoShortcuts
                }
            };
            if bound(|b| b.number == number) && !has_own_shortcut() {
                push_event(UiEvent::Trouble(trouble));
            }
        });
    if let Err(e) = started {
        eprintln!("shortcut: {e}");
    }
}

/// Presses are ignored until the next `bind_shortcut`.
pub(crate) fn pause_shortcut() {
    bound(|b| b.active = false);
}

pub(crate) fn shortcut_is_held() -> bool {
    HELD.load(Ordering::Relaxed)
}

fn listen(trigger: &str, number: u32) -> std::result::Result<(), Refusal> {
    let conn = connect()?;
    let portal = Proxy::new(&conn, PORTAL, PATH, SHORTCUTS)?;
    let mut signals = portal.receive_all_signals()?;
    let session = create_session(&conn, SHORTCUTS)?;
    // Desktops keep the keys of a name they know, so other keys need another.
    let name = format!("dictate-{}", trigger.to_lowercase().replace('+', "-"));
    request(&conn, |token| {
        let shortcut = Options::from([
            ("description", "Start or stop dictating".into()),
            ("preferred_trigger", trigger.into()),
        ]);
        let options = Options::from([("handle_token", token.into())]);
        let args = (&session, [(name.as_str(), shortcut)], "", options);
        conn.call_method(Some(PORTAL), PATH, Some(SHORTCUTS), "BindShortcuts", &args)
    })?;
    let current = bound(|b| {
        let current = b.number == number;
        if current {
            b.session = Some((conn.clone(), session.clone()));
        }
        current
    });
    if !current {
        close(&conn, &session);
        return Ok(());
    }
    for signal in &mut signals {
        if bound(|b| b.number != number) {
            return Ok(());
        }
        let pressed = match signal.header().member().map(|m| m.as_str()) {
            Some("Activated") => true,
            Some("Deactivated") => false,
            _ => continue,
        };
        type Report<'a> = (ObjectPath<'a>, String, u64, HashMap<String, OwnedValue>);
        let body = signal.body();
        let Ok((from, which, ..)) = body.deserialize::<Report>() else {
            continue;
        };
        if from != *session || which != name {
            continue;
        }
        let was_held = HELD.swap(pressed, Ordering::Relaxed);
        if pressed && !was_held {
            let id = bound(|b| b.active.then_some(b.id));
            if let Some(id) = id {
                push_event(UiEvent::Hotkey(id));
            }
        }
    }
    Ok(())
}

/// Written once the user started dictation with a shortcut of the desktop, so
/// that nothing seems to be missing any more.
fn own_shortcut_file() -> io::Result<PathBuf> {
    Ok(base_folder("XDG_STATE_HOME", ".local/state")?.join("voxrilo/own-shortcut"))
}

fn has_own_shortcut() -> bool {
    own_shortcut_file().is_ok_and(|f| f.exists())
}

pub(crate) fn remember_own_shortcut() {
    if !crate::on_wayland() || has_own_shortcut() {
        return;
    }
    let write = || {
        let file = own_shortcut_file()?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(file, "")
    };
    if let Err(e) = write() {
        eprintln!("shortcut: {e}");
    }
}

/// Before Voxrilo is removed.
pub(crate) fn forget_permissions() {
    for file in [permission_file(), own_shortcut_file()]
        .into_iter()
        .flatten()
    {
        // Mostly there is none.
        let _ = fs::remove_file(file);
    }
}
