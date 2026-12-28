//! What the user chose for the whole desktop, and what it is about to do.

use crate::{
    accessibility,
    error::Result,
    shell::{UiEvent, push_event},
};
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};
use zbus::{
    blocking::{Connection, MessageIterator, connection::Builder, fdo::DBusProxy},
    message::Type,
    zvariant::{OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";

/// 0 is no preference, 1 is dark, 2 is light.
static COLOR_SCHEME: AtomicU32 = AtomicU32::new(0);
static STILL: AtomicBool = AtomicBool::new(false);

pub(crate) fn prefers_light() -> bool {
    COLOR_SCHEME.load(Ordering::Relaxed) != 1
}

/// Whether things may move on the screen.
pub(crate) fn wants_motion() -> bool {
    !STILL.load(Ordering::Relaxed)
}

/// Whether the panel with the tray is light, if that can be known: GNOME's is
/// always dark and Plasma's follows the theme.
pub(crate) fn has_light_tray() -> Option<bool> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.contains("KDE") {
        Some(prefers_light())
    } else {
        desktop.contains("GNOME").then_some(false)
    }
}

/// The session bus, shared by everything that only needs quick answers.
pub(crate) fn session() -> Result<Connection> {
    static SESSION: OnceLock<Connection> = OnceLock::new();
    if let Some(conn) = SESSION.get() {
        return Ok(conn.clone());
    }
    let conn = Builder::session()?
        .method_timeout(Duration::from_secs(2))
        .build()?;
    Ok(SESSION.get_or_init(|| conn).clone())
}

/// The font for menus and buttons, if the desktop names one.
pub(crate) fn font_family() -> Option<String> {
    let value = read(&session().ok()?, GNOME, "font-name")?;
    let text = String::try_from(value).ok()?;
    let name = text.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
    (!name.is_empty()).then(|| name.to_owned())
}

fn read(conn: &Connection, group: &str, key: &str) -> Option<OwnedValue> {
    let ask = |method: &str| {
        let args = (group, key);
        let reply = conn.call_method(Some(PORTAL), PORTAL_PATH, Some(SETTINGS), method, &args);
        let value: OwnedValue = reply.ok()?.body().deserialize().ok()?;
        Some(value)
    };
    // The older form wraps the value once more.
    let value = ask("ReadOne").or_else(|| ask("Read"))?;
    match &*value {
        Value::Value(inner) => inner.try_to_owned().ok(),
        _ => Some(value),
    }
}

fn apply(group: &str, key: &str, value: &Value) {
    let number = match value {
        Value::U32(n) => *n,
        Value::Bool(on) => u32::from(*on),
        Value::Value(inner) => return apply(group, key, inner),
        _ => return,
    };
    match (group, key) {
        (APPEARANCE, "color-scheme") => COLOR_SCHEME.store(number, Ordering::Relaxed),
        (APPEARANCE, "reduced-motion") => STILL.store(number == 1, Ordering::Relaxed),
        (GNOME, "enable-animations") => STILL.store(number == 0, Ordering::Relaxed),
        _ => {}
    }
}

/// Learns about the look of the desktop, a locked screen and sleep from now on.
pub(crate) fn watch() {
    let start = |name: &str, work: fn() -> Result<()>| {
        let started = thread::Builder::new().name(name.into()).spawn(move || {
            if let Err(e) = work() {
                eprintln!("desktop: {e}");
            }
        });
        if let Err(e) = started {
            eprintln!("desktop: {e}");
        }
    };
    start("voxrilo-desktop", watch_session);
    start("voxrilo-sleep", watch_sleep);
}

pub(crate) fn stop_watching() {
    accessibility::stop();
}

fn watch_session() -> Result<()> {
    let conn = session()?;
    let messages = MessageIterator::from(&conn);
    let bus = DBusProxy::new(&conn)?;
    for rule in [
        "type='signal',interface='org.freedesktop.portal.Settings',member='SettingChanged'",
        "type='signal',interface='org.freedesktop.ScreenSaver',member='ActiveChanged'",
        "type='signal',interface='org.gnome.ScreenSaver',member='ActiveChanged'",
    ] {
        bus.add_match_rule(rule.try_into()?)?;
    }
    for (group, key) in [
        (GNOME, "enable-animations"),
        (APPEARANCE, "reduced-motion"),
        (APPEARANCE, "color-scheme"),
    ] {
        if let Some(value) = read(&conn, group, key) {
            apply(group, key, &value);
        }
    }
    push_event(UiEvent::PanelRescaled);
    for message in messages {
        let message = message?;
        if message.message_type() != Type::Signal {
            continue;
        }
        let header = message.header();
        let body = message.body();
        match header.member().map(|m| m.as_str()) {
            Some("SettingChanged") => {
                if let Ok((group, key, value)) = body.deserialize::<(String, String, Value)>() {
                    apply(&group, &key, &value);
                    push_event(UiEvent::PanelRescaled);
                }
            }
            Some("ActiveChanged") if body.deserialize().unwrap_or(false) => {
                push_event(UiEvent::Suspending);
            }
            _ => {}
        }
    }
    Ok(())
}

fn watch_sleep() -> Result<()> {
    let conn = Connection::system()?;
    let messages = MessageIterator::from(&conn);
    let rule = "type='signal',interface='org.freedesktop.login1.Manager',member='PrepareForSleep'";
    DBusProxy::new(&conn)?.add_match_rule(rule.try_into()?)?;
    for message in messages {
        let message = message?;
        let sleeps = message
            .header()
            .member()
            .is_some_and(|m| m == "PrepareForSleep")
            && message.body().deserialize().unwrap_or(false);
        if sleeps {
            push_event(UiEvent::Suspending);
        }
    }
    Ok(())
}

/// Puts text on Plasma's clipboard, which on Wayland ignores windows that are
/// not in front.
pub(crate) fn set_plasma_clipboard(text: &str) -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if !crate::on_wayland() || !desktop.contains("KDE") {
        return false;
    }
    let set = |conn: Connection| {
        let klipper = "org.kde.klipper";
        let method = "setClipboardContents";
        conn.call_method(
            Some(klipper),
            "/klipper",
            Some("org.kde.klipper.klipper"),
            method,
            &text,
        )
    };
    session().is_ok_and(|conn| set(conn).is_ok())
}

/// Options and results of portals.
pub(crate) type Details = HashMap<String, OwnedValue>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_the_desktop_are_followed() {
        apply(APPEARANCE, "color-scheme", &Value::from(1_u32));
        assert!(!prefers_light());
        apply(
            APPEARANCE,
            "color-scheme",
            &Value::Value(Box::new(Value::from(0_u32))),
        );
        assert!(prefers_light());
        apply(GNOME, "enable-animations", &Value::from(false));
        assert!(!wants_motion());
        apply(APPEARANCE, "reduced-motion", &Value::from(0_u32));
        assert!(wants_motion());
    }
}
