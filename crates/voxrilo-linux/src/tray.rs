//! The tray icon and its menu, through the interfaces StatusNotifierItem and
//! DBusMenu. The desktop draws both, so the menu looks and works like its own.

use crate::{
    canvas::{Canvas, Color, Rect},
    desktop,
    error::Result,
    shell::{Handle, UiEvent, push_event},
};
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};
use zbus::{
    blocking::Connection,
    fdo, interface,
    zvariant::{ObjectPath, OwnedValue, Value},
};

const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// The menu waits this long for the app to bring it up to date.
const UPDATE_LIMIT: Duration = Duration::from_millis(150);
/// Entries that are not commands get numbers from here on.
const OTHERS: i32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    /// `id` must not be 0, which stands for "nothing chosen".
    Command {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        /// What is chosen in it now.
        value: String,
        items: Vec<MenuItem>,
    },
    Separator,
}

#[derive(Default)]
struct Shown {
    tooltip: String,
    recording: bool,
    items: Vec<MenuItem>,
    /// Goes up with each change of the menu.
    revision: u32,
    /// Goes up each time the app hands over a menu, changed or not.
    handed_over: u32,
}

#[derive(Default)]
struct Shared {
    shown: Mutex<Shown>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static SHARED: std::sync::LazyLock<Arc<Shared>> = std::sync::LazyLock::new(Arc::default);

/// There is one per program. Without a tray on this desktop it does nothing.
pub struct Tray(());

impl Tray {
    pub fn new(_: Handle, tooltip: &str) -> Result<Self> {
        tooltip.clone_into(&mut SHARED.lock().tooltip);
        thread::Builder::new()
            .name("voxrilo-tray".into())
            .spawn(|| {
                if let Err(e) = serve() {
                    eprintln!("tray: {e}");
                }
            })?;
        // The menu has to be there before it is opened.
        push_event(UiEvent::TrayMenu);
        Ok(Self(()))
    }

    /// Nothing to do: `serve` notices when the tray comes back.
    pub fn restore(&mut self) -> Result<()> {
        Ok(())
    }

    pub fn set_recording(&mut self, recording: bool) -> Result<()> {
        if std::mem::replace(&mut SHARED.lock().recording, recording) == recording {
            return Ok(());
        }
        signal(ITEM, "org.kde.StatusNotifierItem", "NewIcon", &())
    }

    pub fn set_tip(&mut self, tooltip: &str) -> Result<()> {
        tooltip.clone_into(&mut SHARED.lock().tooltip);
        signal(ITEM, "org.kde.StatusNotifierItem", "NewToolTip", &())
    }

    /// Brings the menu up to date, which the desktop is about to open.
    pub fn open_menu(&self, items: Vec<MenuItem>) -> Result<()> {
        publish(items);
        Ok(())
    }
}

pub(crate) fn publish(items: Vec<MenuItem>) {
    let revision = {
        let mut shown = SHARED.lock();
        shown.handed_over += 1;
        let changed = shown.items != items;
        if changed {
            shown.items = items;
            shown.revision += 1;
        }
        changed.then_some(shown.revision)
    };
    SHARED.news.notify_all();
    if let Some(revision) = revision
        && let Err(e) = signal(
            MENU,
            "com.canonical.dbusmenu",
            "LayoutUpdated",
            &(revision, 0),
        )
    {
        eprintln!("tray: {e}");
    }
}

fn signal<B>(path: &str, interface: &str, name: &str, body: &B) -> Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    // Without a session bus there is no tray either.
    if let Ok(conn) = desktop::session() {
        conn.emit_signal(None::<&str>, path, interface, name, body)?;
    }
    Ok(())
}

/// Offers the icon to the tray, and again whenever a tray starts.
fn serve() -> Result<()> {
    let conn = desktop::session()?;
    conn.object_server().at(ITEM, Item)?;
    conn.object_server().at(MENU, Menu)?;
    let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    conn.request_name(name.as_str())?;
    let watcher = zbus::blocking::Proxy::new(&conn, WATCHER, "/StatusNotifierWatcher", WATCHER)?;
    let changes = watcher.receive_owner_changed()?;
    register(&conn, &name);
    for owner in changes {
        if owner.is_some() {
            register(&conn, &name);
        }
    }
    Ok(())
}

fn register(conn: &Connection, name: &str) {
    // Fails if no tray is running, which is fine.
    let _ = conn.call_method(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &name,
    );
}

type Pixmap = (i32, i32, Vec<u8>);

struct Item;

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "voxrilo"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Voxrilo"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        let recording = SHARED.lock().recording;
        let look = match (recording, desktop::has_light_tray()) {
            (true, _) => IconLook::Bare(crate::overlay::LIVE),
            (false, Some(true)) => IconLook::Bare(DARK),
            (false, Some(false)) => IconLook::Bare(WHITE),
            (false, None) => IconLook::Tile,
        };
        [22, 32, 48].map(|size| draw_icon(size, look)).to_vec()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let tooltip = SHARED.lock().tooltip.clone();
        (String::new(), Vec::new(), tooltip, String::new())
    }

    /// A left click opens the menu too.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU)
    }

    /// Only from trays that do not open the menu themselves.
    fn activate(&self, _x: i32, _y: i32) {
        push_event(UiEvent::SecondInstance);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        push_event(UiEvent::Toggle);
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

const WHITE: Color = Color(0x00FF_FFFF);
const DARK: Color = Color(0x0017_181A);

#[derive(Clone, Copy)]
enum IconLook {
    Bare(Color),
    /// White on a dark tile, which can be seen on any panel.
    Tile,
}

/// The mark: a text cursor opened into a waveform. Bytes run from alpha to blue.
fn draw_icon(size: i32, look: IconLook) -> Pixmap {
    let mut canvas = Canvas::new(size, size);
    let whole = size as f32;
    let (color, inset) = match look {
        IconLook::Bare(color) => (color, 0.0),
        IconLook::Tile => {
            let tile = Rect {
                x: 0.0,
                y: 0.0,
                w: whole,
                h: whole,
            };
            canvas.fill(tile, whole * 0.22, DARK, 1.0);
            (WHITE, whole * 0.14)
        }
    };
    let unit = (whole - 2.0 * inset) / 16.0;
    for (i, height) in [3.0, 8.0, 14.0, 8.0, 3.0].into_iter().enumerate() {
        let bar = Rect {
            x: inset + (1.0 + i as f32 * 3.0) * unit,
            y: inset + (16.0 - height) / 2.0 * unit,
            w: 2.0 * unit,
            h: height * unit,
        };
        canvas.fill(bar, unit, color, 1.0);
    }
    let straight = |p: &u32| {
        // The canvas multiplies colors by alpha, trays do not.
        let alpha = p >> 24;
        let channel = |shift: u32| {
            let value = (p >> shift & 0xFF) * 255;
            value.checked_div(alpha).unwrap_or(0).min(255) as u8
        };
        [alpha as u8, channel(16), channel(8), channel(0)]
    };
    let bytes = canvas.pixels().iter().flat_map(straight).collect();
    (size, size, bytes)
}

type Properties = HashMap<String, OwnedValue>;
/// Number, properties and children.
type Node = (i32, Properties, Vec<OwnedValue>);

struct Menu;

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> fdo::Result<(u32, Node)> {
        let shown = SHARED.lock();
        let tree = tree(&shown.items);
        let node = tree
            .find(parent)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no entry {parent}")))?;
        Ok((
            shown.revision,
            node.export(depth).map_err(zbus::Error::from)?,
        ))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _names: Vec<String>,
    ) -> fdo::Result<Vec<(i32, Properties)>> {
        let shown = SHARED.lock();
        let tree = tree(&shown.items);
        let known = ids.into_iter().filter_map(|id| tree.find(id));
        known
            .map(|e| Ok((e.id, e.properties().map_err(zbus::Error::from)?)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> fdo::Result<OwnedValue> {
        let shown = SHARED.lock();
        let found = tree(&shown.items)
            .find(id)
            .and_then(|e| e.properties().ok()?.remove(name));
        found.ok_or_else(|| fdo::Error::InvalidArgs(format!("no {name} for entry {id}")))
    }

    fn event(&self, id: i32, kind: &str, _data: Value<'_>, _time: u32) {
        if kind == "clicked"
            && let Some(id) = u32::try_from(id)
                .ok()
                .filter(|id| (1..OTHERS as u32).contains(id))
        {
            push_event(UiEvent::MenuChosen(id));
        }
    }

    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        for (id, kind, data, time) in events {
            self.event(id, &kind, data, time);
        }
        Vec::new()
    }

    /// Returns whether the menu has changed.
    fn about_to_show(&self, id: i32) -> bool {
        id == 0 && refresh()
    }

    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let changed = ids.contains(&0) && refresh();
        (if changed { vec![0] } else { Vec::new() }, Vec::new())
    }
}

/// Lets the app bring the menu up to date and waits for it.
fn refresh() -> bool {
    let shown = SHARED.lock();
    let (handed_over, revision) = (shown.handed_over, shown.revision);
    push_event(UiEvent::TrayMenu);
    let (shown, _) = SHARED
        .news
        .wait_timeout_while(shown, UPDATE_LIMIT, |s| s.handed_over == handed_over)
        .unwrap_or_else(PoisonError::into_inner);
    shown.revision != revision
}

/// An entry with its number.
struct Entry<'a> {
    id: i32,
    /// `None` for the menu itself.
    item: Option<&'a MenuItem>,
    children: Vec<Entry<'a>>,
}

fn tree(items: &[MenuItem]) -> Entry<'_> {
    fn number<'a>(items: &'a [MenuItem], next: &mut i32) -> Vec<Entry<'a>> {
        let entry = |item: &'a MenuItem| {
            let id = match item {
                MenuItem::Command { id, .. } => *id as i32,
                _ => {
                    *next += 1;
                    *next
                }
            };
            let children = match item {
                MenuItem::Submenu { items, .. } => number(items, next),
                _ => Vec::new(),
            };
            Entry {
                id,
                item: Some(item),
                children,
            }
        };
        items.iter().map(entry).collect()
    }
    Entry {
        id: 0,
        item: None,
        children: number(items, &mut OTHERS.clone()),
    }
}

impl<'a> Entry<'a> {
    fn find(&self, id: i32) -> Option<&Entry<'a>> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(id))
    }

    /// A negative depth stands for everything.
    fn export(&self, depth: i32) -> zbus::zvariant::Result<Node> {
        let children = if depth == 0 {
            Vec::new()
        } else {
            let child = |c: &Entry<'a>| OwnedValue::try_from(Value::from(c.export(depth - 1)?));
            self.children
                .iter()
                .map(child)
                .collect::<std::result::Result<_, _>>()?
        };
        Ok((self.id, self.properties()?, children))
    }

    fn properties(&self) -> zbus::zvariant::Result<Properties> {
        let mut all: Vec<(&str, Value)> = Vec::new();
        // A single underscore would mark a shortcut letter.
        let plain = |label: &str| label.replace('_', "__");
        match self.item {
            None => all.push(("children-display", "submenu".into())),
            Some(MenuItem::Separator) => all.push(("type", "separator".into())),
            Some(MenuItem::Submenu { label, value, .. }) => {
                let label = if value.is_empty() {
                    plain(label)
                } else {
                    format!("{}: {}", plain(label), plain(value))
                };
                all.push(("label", label.into()));
                all.push(("children-display", "submenu".into()));
            }
            Some(MenuItem::Command {
                label,
                checked,
                enabled,
                ..
            }) => {
                let (label, keys) = label.split_once('\t').unwrap_or((label, ""));
                all.push(("label", plain(label).into()));
                all.push(("enabled", (*enabled).into()));
                if !keys.is_empty() {
                    all.push(("shortcut", vec![shortcut(keys)].into()));
                }
                if *checked {
                    all.push(("toggle-type", "radio".into()));
                    all.push(("toggle-state", 1.into()));
                }
            }
        }
        all.into_iter()
            .map(|(name, value)| Ok((name.to_owned(), OwnedValue::try_from(value)?)))
            .collect()
    }
}

fn shortcut(keys: &str) -> Vec<String> {
    let name = |key: &str| match key {
        "Ctrl" => "Control".into(),
        key if key.chars().count() == 1 => key.to_lowercase(),
        key => key.into(),
    };
    keys.split('+').map(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<MenuItem> {
        let command = |id, label: &str, checked| MenuItem::Command {
            id,
            label: label.into(),
            checked,
            enabled: true,
        };
        vec![
            command(1, "Start_now\tCtrl+Alt+D", false),
            MenuItem::Separator,
            MenuItem::Submenu {
                label: "Microphone".into(),
                value: "USB".into(),
                items: vec![command(400, "Default", false), command(401, "USB", true)],
            },
        ]
    }

    #[test]
    fn entries_are_found_by_their_command() {
        let items = items();
        let tree = tree(&items);
        assert_eq!(tree.find(401).unwrap().item, Some(&items_at(&items, 2)[1]));
        assert_eq!(tree.find(OTHERS + 2).unwrap().children.len(), 2);
        assert!(tree.find(77).is_none());
        let (_, _, children) = tree.export(-1).unwrap();
        assert_eq!(children.len(), 3);
        assert!(tree.export(0).unwrap().2.is_empty());
    }

    fn items_at(items: &[MenuItem], at: usize) -> &[MenuItem] {
        match &items[at] {
            MenuItem::Submenu { items, .. } => items,
            _ => &[],
        }
    }

    #[test]
    fn labels_shortcuts_and_marks_reach_the_desktop() {
        let items = items();
        let tree = tree(&items);
        let text = |id: i32, name: &str| {
            let properties = tree.find(id).unwrap().properties().unwrap();
            format!("{:?}", properties.get(name).map(|v| &**v))
        };
        assert!(text(1, "label").contains("Start__now"));
        assert!(text(1, "shortcut").contains("Control"));
        assert!(text(OTHERS + 2, "label").contains("Microphone: USB"));
        assert!(text(401, "toggle-type").contains("radio"));
        assert_eq!(text(400, "toggle-type"), "None");
    }

    #[test]
    fn the_icon_is_not_multiplied_by_alpha() {
        let (w, h, bytes) = draw_icon(22, IconLook::Bare(Color(0x00FF_5B2E)));
        assert_eq!(bytes.len() as i32, w * h * 4);
        let pixels = bytes.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| p[0] == 255));
        // Close to the color, however thin the edge is.
        let edge = pixels.iter().filter(|p| p[0] > 40);
        let near = |a: u8, b: u8| a.abs_diff(b) < 8;
        assert!({ edge }.all(|p| near(p[1], 0xFF) && near(p[2], 0x5B) && near(p[3], 0x2E)));
    }
}
