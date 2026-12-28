//! The settings and setup window.
//!
//! The app hands over a flat list of widgets, which are drawn here. Tab, Space,
//! Enter, Escape and the arrows work as in other apps. Widgets keep their
//! identity by id, so an update does not lose the keyboard focus.

use crate::{
    canvas::{Canvas, Color, Font, Rect, measure},
    clipboard, desktop,
    display::{Area, display},
    error::Result,
    hotkey,
    keys::{self, Press},
    menu::{self, Anchor},
    overlay::{LIVE, is_light},
    shell::{UiEvent, push_event},
    textbox::{Inks, TextBox, Wish},
    tray::MenuItem,
};
use std::{cell::RefCell, time::Instant};
use x11rb::{
    connection::Connection,
    cursor,
    properties::{WmHints, WmSizeHints, WmSizeHintsSpecification},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux,
            ConnectionExt as _, CreateWindowAux, Cursor, EventMask, NotifyDetail, NotifyMode,
            PropMode, Window, WindowClass,
        },
    },
    resource_manager,
    wrapper::ConnectionExt as _,
};
use xkeysym::Keysym;

/// Free space between the frame of a text box and its text.
const INSET: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// Unique among buttons and text boxes, from 10 up. 0 for the rest.
    pub id: u32,
    /// In design pixels, from the top left of the window.
    pub rect: Rect,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Label {
        text: String,
        size: f32,
        bold: bool,
        ink: Ink,
    },
    /// A shaded area behind other widgets.
    Surface {
        radius: f32,
    },
    Line,
    Button {
        label: String,
        /// For screen readers.
        name: String,
        look: Look,
    },
    /// Several lines of text, set when the box first appears.
    TextBox {
        text: String,
    },
    /// Microphone level, from the newest in the middle outwards.
    Meter {
        levels: Vec<f32>,
        live: bool,
    },
    /// Percent.
    Progress(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Normal,
    Dim,
    Warning,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Plain,
    Primary,
    /// No border.
    Quiet,
    /// An entry in the list of pages.
    Page {
        current: bool,
    },
    /// Opens a list.
    Choice,
    Switch {
        on: bool,
    },
    /// A large option with a second line.
    Tile {
        note: String,
        side: String,
        selected: bool,
    },
    /// Waits for a key combination while `active`.
    Keys {
        active: bool,
    },
}

struct Palette {
    page: Color,
    side: Color,
    ink: Color,
    dim: Color,
    line: Color,
    edge: Color,
    selected: Color,
    pressed: Color,
    off: Color,
    warning: Color,
}

const LIGHT: Palette = Palette {
    page: Color(0x00FF_FFFF),
    side: Color(0x00F4_F4F5),
    ink: Color(0x0017_181A),
    dim: Color(0x005C_5F67),
    line: Color(0x00E4_E4E7),
    edge: Color(0x00C4_C5CA),
    selected: Color(0x00E3_E3E6),
    pressed: Color(0x00D2_D3D7),
    off: Color(0x0085_888F),
    warning: Color(0x00C2_380F),
};
const DARK: Palette = Palette {
    page: Color(0x001C_1D20),
    side: Color(0x0014_1517),
    ink: Color(0x00F4_F4F5),
    dim: Color(0x00A9_ACB3),
    line: Color(0x0030_3237),
    edge: Color(0x0053_565D),
    selected: Color(0x002E_3035),
    pressed: Color(0x003E_4147),
    off: Color(0x007C_7F87),
    warning: Color(0x00FF_8A66),
};

/// One window at a time. Never borrowed while the app or a list is called.
struct State {
    window: Window,
    pointers: Pointers,
    scale: f32,
    light: bool,
    size: (i32, i32),
    widgets: Vec<Widget>,
    boxes: Vec<(u32, TextBox)>,
    /// Widget numbers; 0 stands for none.
    focus: u32,
    hovered: u32,
    /// Holds the mouse button or Space.
    pressed: u32,
    /// The key that is down, so that repeats do not count.
    held_key: Option<u8>,
    /// Whether the window has the keyboard.
    active: bool,
    /// Focus rings appear with the first use of the keyboard.
    show_focus: bool,
    reading_keys: bool,
    /// Whether the caret was on when it was last drawn.
    caret: bool,
    /// Pixels to draw again.
    dirty: Vec<Area>,
}

struct Pointers {
    arrow: Cursor,
    text: Cursor,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T: Default>(action: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(|state| state.as_mut().map(action).unwrap_or_default())
}

pub struct Panel {
    window: Window,
    title: String,
    shown: bool,
}

impl Panel {
    /// Only one panel can be open at a time.
    pub fn new(title: &str) -> Result<Self> {
        let display = display()?;
        let (conn, atoms) = (&display.conn, &display.atoms);
        let window = conn.generate_id()?;
        let (depth, visual, _) = display.look(false);
        let events = EventMask::EXPOSURE
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::LEAVE_WINDOW
            | EventMask::FOCUS_CHANGE;
        conn.create_window(
            depth,
            window,
            display.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new().event_mask(events),
        )?;
        display.set_text(window, atoms._NET_WM_NAME, title)?;
        let (replace, string) = (PropMode::REPLACE, AtomEnum::STRING);
        let name = AtomEnum::WM_NAME;
        conn.change_property8(replace, window, name, string, title.as_bytes())?;
        let class = AtomEnum::WM_CLASS;
        conn.change_property8(replace, window, class, string, b"voxrilo\0Voxrilo\0")?;
        let (protocols, atom) = (atoms.WM_PROTOCOLS, AtomEnum::ATOM);
        conn.change_property32(replace, window, protocols, atom, &[atoms.WM_DELETE_WINDOW])?;
        let number = AtomEnum::CARDINAL;
        let process = [std::process::id()];
        conn.change_property32(replace, window, atoms._NET_WM_PID, number, &process)?;
        conn.change_property32(replace, window, atoms._NET_WM_ICON, number, &icon())?;
        // The process number only counts together with the name of the computer.
        let name = rustix::system::uname();
        let machine = AtomEnum::WM_CLIENT_MACHINE;
        conn.change_property8(replace, window, machine, string, name.nodename().to_bytes())?;
        WmHints {
            input: Some(true),
            ..WmHints::new()
        }
        .set(conn, window)?;
        // Works without it, only that a held key then counts again and again.
        let _ = hotkey::report_releases_once();
        STATE.set(Some(State {
            window,
            pointers: Pointers::load(),
            scale: 1.0,
            light: true,
            size: (0, 0),
            widgets: Vec::new(),
            boxes: Vec::new(),
            focus: 0,
            hovered: 0,
            pressed: 0,
            held_key: None,
            active: false,
            show_focus: false,
            reading_keys: false,
            caret: true,
            dirty: Vec::new(),
        }));
        Ok(Self {
            window,
            title: title.to_owned(),
            shown: false,
        })
    }

    /// Replaces the content. `size` is the inner size in design pixels.
    pub fn show(&mut self, size: (f32, f32), widgets: Vec<Widget>) -> Result<()> {
        let display = display()?;
        let scale = display.scale();
        let light = is_light();
        let pixels = (
            (size.0 * scale).round() as i32,
            (size.1 * scale).round() as i32,
        );
        let changed_look = with(|state| {
            let changed = !self.shown || state.light != light;
            state.replace(widgets, pixels, scale, light);
            changed
        });
        if changed_look {
            let variant: &[u8] = if light { b"light" } else { b"dark" };
            let (name, kind) = (display.atoms._GTK_THEME_VARIANT, display.atoms.UTF8_STRING);
            display
                .conn
                .change_property8(PropMode::REPLACE, self.window, name, kind, variant)?;
        }
        self.resize(pixels)?;
        if !self.shown {
            self.shown = true;
            display.conn.map_window(self.window)?;
            self.bring_to_front();
        }
        with(|state| Some(state.paint())).unwrap_or(Ok(()))
    }

    pub fn bring_to_front(&self) {
        let raise = || -> Result<()> {
            let display = display()?;
            // 2 stands for a direct wish of the user, 1 for one of the app alone.
            let data = [2, x11rb::CURRENT_TIME, 0, 0, 0];
            let name = display.atoms._NET_ACTIVE_WINDOW;
            let message = ClientMessageEvent::new(32, self.window, name, data);
            let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
            display.conn.map_window(self.window)?;
            display.conn.send_event(false, display.root, to, message)?;
            display.flush()
        };
        if let Err(e) = raise() {
            eprintln!("{}: {e}", self.title);
        }
    }

    pub fn focus(&self, id: u32) {
        with(|state| state.set_focus(id));
    }

    /// Redraws only the meter.
    pub fn set_levels(&self, new: &[f32]) {
        with(|state| {
            let meter = state.widgets.iter_mut().find_map(|w| match &mut w.kind {
                Kind::Meter { levels, live } => {
                    levels.clear();
                    levels.extend_from_slice(new);
                    *live = true;
                    Some(w.rect)
                }
                _ => None,
            });
            if let Some(meter) = meter {
                state.touch(meter);
            }
        });
    }

    /// While on, key presses arrive as `UiEvent::PanelKeys`.
    pub fn read_keys(&self, on: bool) {
        with(|state| state.reading_keys = on);
    }

    /// The content of a text box, with `\n` line ends.
    pub fn text(&self, id: u32) -> Option<String> {
        with(|state| Some(state.text_box(id)?.text()))
    }

    /// Opens a list below a button.
    pub fn open_list(&self, id: u32, items: Vec<MenuItem>) -> Result<()> {
        let found = with(|state| {
            let widget = state.widgets.iter().find(|w| w.id == id)?;
            Some((to_pixels(state.scaled(widget.rect)), widget.rect.w))
        });
        let (Some((r, width)), Some(window)) = (found, display()?.window_area(self.window)) else {
            return Ok(());
        };
        let area = Area {
            x: window.x + r.x,
            y: window.y + r.y,
            ..r
        };
        let anchor = Anchor {
            area,
            width: width.max(220.0),
        };
        menu::open(items, anchor)
    }

    /// The window has a fixed size, and starts in the middle of the screen.
    fn resize(&self, (w, h): (i32, i32)) -> Result<()> {
        let display = display()?;
        let mut hints = WmSizeHints::new();
        hints.min_size = Some((w, h));
        hints.max_size = Some((w, h));
        let mut wanted = ConfigureWindowAux::new().width(w as u32).height(h as u32);
        if !self.shown {
            let area = display.free_area(None);
            let x = area.x + ((area.w - w) / 2).max(0);
            let y = area.y + ((area.h - h) / 2).max(0);
            hints.position = Some((WmSizeHintsSpecification::ProgramSpecified, x, y));
            wanted = wanted.x(x).y(y);
        }
        hints.set_normal_hints(&display.conn, self.window)?;
        display.conn.configure_window(self.window, &wanted)?;
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        menu::close();
        STATE.set(None);
        if let Ok(display) = display() {
            let _ = display.conn.destroy_window(self.window);
            let _ = display.flush();
        }
    }
}

impl Pointers {
    /// The shapes of the desktop. 0 keeps the one of the window below.
    fn load() -> Self {
        let handle = || {
            let conn = &display().ok()?.conn;
            let resources = resource_manager::new_from_default(conn).ok()?;
            cursor::Handle::new(conn, 0, &resources).ok()?.reply().ok()
        };
        let handle = handle();
        let load = |name: &str| {
            let conn = &display().ok()?.conn;
            handle.as_ref()?.load_cursor(conn, name).ok()
        };
        Self {
            arrow: load("left_ptr").unwrap_or(x11rb::NONE),
            text: load("xterm").unwrap_or(x11rb::NONE),
        }
    }
}

/// The program icon, in the form windows carry it.
fn icon() -> Vec<u32> {
    let mut data = Vec::new();
    for size in [32, 64, 128] {
        let unit = size as f32 / 32.0;
        let mut canvas = Canvas::new(size, size);
        let part = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: x * unit,
            y: y * unit,
            w: w * unit,
            h: h * unit,
        };
        let page = part(0.0, 0.0, 32.0, 32.0);
        canvas.fill(page, 7.0 * unit, Color(0x0017_181A), 1.0);
        for (i, h) in [5.0, 12.0, 20.0, 12.0, 5.0].into_iter().enumerate() {
            let bar = part(5.5 + i as f32 * 4.5, (32.0 - h) / 2.0, 3.0, h);
            canvas.fill(bar, 1.5 * unit, Color(0x00FF_FFFF), 1.0);
        }
        data.extend([size as u32, size as u32]);
        data.extend(canvas.pixels());
    }
    data
}

fn is_focusable(widget: &Widget) -> bool {
    matches!(widget.kind, Kind::Button { .. } | Kind::TextBox { .. })
}

impl State {
    fn palette(&self) -> &'static Palette {
        if self.light { &LIGHT } else { &DARK }
    }

    fn scaled(&self, r: Rect) -> Rect {
        Rect {
            x: r.x * self.scale,
            y: r.y * self.scale,
            w: r.w * self.scale,
            h: r.h * self.scale,
        }
    }

    fn replace(&mut self, widgets: Vec<Widget>, size: (i32, i32), scale: f32, light: bool) {
        let same_look = self.size == size && self.scale == scale && self.light == light;
        (self.size, self.scale, self.light) = (size, scale, light);
        let old = std::mem::replace(&mut self.widgets, widgets);
        if same_look {
            // Only what changed is drawn again.
            for (one, other) in [(&old, &self.widgets), (&self.widgets, &old)] {
                let gone = one.iter().filter(|w| !other.contains(w));
                let areas: Vec<Rect> = gone.map(|w| w.rect).collect();
                for area in areas {
                    let area = to_pixels(grown(self.scaled(area), 1.0));
                    self.dirty.push(area);
                }
            }
        } else {
            self.touch_all();
        }
        self.update_boxes();
        let find = |id: u32| self.widgets.iter().any(|w| w.id == id && is_focusable(w));
        if !find(self.hovered) {
            self.hovered = 0;
        }
        if !find(self.pressed) {
            self.pressed = 0;
        }
        if !find(self.focus) {
            let first = self.widgets.iter().find(|w| is_focusable(w));
            self.focus = first.map_or(0, |w| w.id);
        }
    }

    fn update_boxes(&mut self) {
        let mut old = std::mem::take(&mut self.boxes);
        for widget in &self.widgets {
            let Kind::TextBox { text } = &widget.kind else {
                continue;
            };
            let r = self.scaled(grown(widget.rect, -INSET));
            let known = old.iter().position(|(id, _)| *id == widget.id);
            let text_box = match known {
                Some(at) => {
                    let mut text_box = old.swap_remove(at).1;
                    text_box.resize((r.w, r.h), self.scale);
                    text_box
                }
                None => TextBox::new(text, (r.w, r.h), self.scale),
            };
            self.boxes.push((widget.id, text_box));
        }
    }

    fn text_box(&mut self, id: u32) -> Option<&mut TextBox> {
        let found = self.boxes.iter_mut().find(|(i, _)| *i == id);
        found.map(|(_, text_box)| text_box)
    }

    fn rect(&self, id: u32) -> Option<Rect> {
        self.widgets.iter().find(|w| w.id == id).map(|w| w.rect)
    }

    fn touch(&mut self, rect: Rect) {
        self.dirty.push(to_pixels(self.scaled(rect)));
    }

    fn touch_widget(&mut self, id: u32) {
        if id != 0
            && let Some(rect) = self.rect(id)
        {
            self.touch(rect);
        }
    }

    fn touch_all(&mut self) {
        self.dirty.clear();
        let (w, h) = self.size;
        self.dirty.push(Area { x: 0, y: 0, w, h });
    }

    fn set_focus(&mut self, id: u32) {
        if self.focus == id || !self.widgets.iter().any(|w| w.id == id && is_focusable(w)) {
            return;
        }
        let before = std::mem::replace(&mut self.focus, id);
        if self.active && self.text_box(before).is_some() {
            push_event(UiEvent::PanelEdited(before));
        }
        if let Some(text_box) = self.text_box(id) {
            text_box.wake();
        }
        self.touch_widget(before);
        self.touch_widget(id);
    }

    fn move_focus(&mut self, forward: bool) {
        self.show_focus = true;
        let ids = self.widgets.iter().filter(|w| is_focusable(w));
        let ids: Vec<u32> = ids.map(|w| w.id).collect();
        if ids.is_empty() {
            return;
        }
        let at = ids.iter().position(|id| *id == self.focus).unwrap_or(0);
        let step = if forward { 1 } else { ids.len() - 1 };
        self.set_focus(ids[(at + step) % ids.len()]);
        // The ring may be new even if the focus is not.
        self.touch_widget(self.focus);
    }

    /// The button or text box at a place in pixels.
    fn at(&self, x: i16, y: i16) -> u32 {
        let (x, y) = (f32::from(x) / self.scale, f32::from(y) / self.scale);
        let inside = |w: &&Widget| {
            let r = w.rect;
            is_focusable(w) && (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y)
        };
        self.widgets.iter().rev().find(inside).map_or(0, |w| w.id)
    }

    fn hover(&mut self, id: u32) {
        if self.hovered == id {
            return;
        }
        let before = std::mem::replace(&mut self.hovered, id);
        self.touch_widget(before);
        self.touch_widget(id);
        let pointer = if self.text_box(id).is_some() {
            self.pointers.text
        } else {
            self.pointers.arrow
        };
        if let Ok(display) = display() {
            let look = ChangeWindowAttributesAux::new().cursor(pointer);
            let _ = display.conn.change_window_attributes(self.window, &look);
        }
    }

    fn press(&mut self, id: u32) {
        let before = std::mem::replace(&mut self.pressed, id);
        self.touch_widget(before);
        self.touch_widget(id);
    }

    /// Coordinates inside a text box.
    fn inside(&self, id: u32, x: i16, y: i16) -> Option<(i32, i32)> {
        let r = self.scaled(grown(self.rect(id)?, -INSET));
        Some((i32::from(x) - r.x as i32, i32::from(y) - r.y as i32))
    }

    fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        let focus = self.focus;
        if let Some(text_box) = self.text_box(focus) {
            text_box.wake();
            if !active {
                push_event(UiEvent::PanelEdited(focus));
            }
        }
        if !active {
            self.press(0);
            self.held_key = None;
        }
        self.touch_widget(focus);
    }

    fn key(&mut self, press: &Press, key: u8) -> Option<Wish> {
        let repeated = self.held_key.replace(key) == Some(key);
        if self.reading_keys {
            if !repeated {
                push_event(UiEvent::PanelKeys {
                    key: hotkey::number(press.symbol),
                    ctrl: press.ctrl,
                    alt: press.alt,
                    shift: press.shift,
                    win: press.win,
                });
            }
            return None;
        }
        let focus = self.focus;
        match press.symbol {
            Keysym::Tab | Keysym::ISO_Left_Tab if !press.ctrl && !press.alt => {
                self.move_focus(!press.shift && press.symbol == Keysym::Tab);
                return None;
            }
            Keysym::Escape => {
                push_event(UiEvent::PanelClosed);
                return None;
            }
            Keysym::w | Keysym::q if press.ctrl => {
                push_event(UiEvent::PanelClosed);
                return None;
            }
            _ => {}
        }
        if let Some(text_box) = self.text_box(focus) {
            let wish = text_box.key(press);
            self.touch_widget(focus);
            return wish;
        }
        match press.symbol {
            Keysym::Down | Keysym::KP_Down | Keysym::Right | Keysym::KP_Right => {
                self.move_focus(true);
            }
            Keysym::Up | Keysym::KP_Up | Keysym::Left | Keysym::KP_Left => self.move_focus(false),
            Keysym::Return | Keysym::KP_Enter if !repeated && focus != 0 => {
                push_event(UiEvent::PanelClick(focus));
            }
            // As everywhere, it counts when the key is let go.
            Keysym::space if !repeated => {
                self.show_focus = true;
                self.press(focus);
            }
            _ => {}
        }
        None
    }

    fn paint(&mut self) -> Result<()> {
        let areas = joined(std::mem::take(&mut self.dirty));
        let display = display()?;
        for area in areas {
            let (x, y) = (area.x.max(0), area.y.max(0));
            let area = Area {
                x,
                y,
                w: (area.x + area.w).min(self.size.0) - x,
                h: (area.y + area.h).min(self.size.1) - y,
            };
            if area.w > 0 && area.h > 0 {
                let canvas = self.draw(area);
                display.put(self.window, &canvas, (x, y), false)?;
            }
        }
        display.flush()
    }

    /// Draws everything inside `area`.
    fn draw(&mut self, area: Area) -> Canvas {
        let (palette, scale) = (self.palette(), self.scale);
        let mut canvas = Canvas::new(area.w, area.h);
        let all = Rect {
            x: 0.0,
            y: 0.0,
            w: area.w as f32,
            h: area.h as f32,
        };
        canvas.fill(grown(all, 2.0), 0.0, palette.page, 1.0);
        let caret = self.caret && self.active;
        let ring = self.show_focus && self.active;
        for widget in &self.widgets {
            let mut r = self.scaled(widget.rect);
            r.x -= area.x as f32;
            r.y -= area.y as f32;
            if r.x > all.w || r.y > all.h || r.x + r.w < 0.0 || r.y + r.h < 0.0 {
                continue;
            }
            let focused = widget.id != 0 && self.focus == widget.id;
            match &widget.kind {
                Kind::Surface { radius } => canvas.fill(r, radius * scale, palette.side, 1.0),
                Kind::Line => canvas.fill(r, 0.0, palette.line, 1.0),
                Kind::Label {
                    text,
                    size,
                    bold,
                    ink,
                } => {
                    let ink = match ink {
                        Ink::Normal => palette.ink,
                        Ink::Dim => palette.dim,
                        Ink::Warning => palette.warning,
                    };
                    canvas.text(
                        text,
                        r,
                        Font {
                            size: size * scale,
                            bold: *bold,
                        },
                        ink,
                    );
                }
                Kind::TextBox { .. } => {
                    let (width, color) = if focused && self.active {
                        (2.0 * scale.max(1.0), palette.ink)
                    } else {
                        (scale.max(1.0), palette.edge)
                    };
                    canvas.outline(r, 8.0 * scale, width, color);
                    let found = self.boxes.iter_mut().find(|(id, _)| *id == widget.id);
                    if let Some((_, text_box)) = found {
                        let inks = Inks {
                            text: palette.ink,
                            selection: palette.pressed,
                        };
                        let inside = grown(r, -INSET * scale);
                        text_box.draw(&mut canvas, inside, &inks, focused && caret);
                    }
                }
                Kind::Progress(percent) => {
                    canvas.fill(r, r.h / 2.0, palette.line, 1.0);
                    let w = r.w * f32::from(*percent) / 100.0;
                    canvas.fill(Rect { w, ..r }, r.h / 2.0, palette.ink, 1.0);
                }
                Kind::Meter { levels, live } => {
                    let bars = levels.len().max(1) * 2 - 1;
                    let step = r.w / bars as f32;
                    for i in 0..bars {
                        let level = levels.get(i.abs_diff(bars / 2)).copied().unwrap_or(0.0);
                        let h = (4.0 * scale + (r.h - 4.0 * scale) * level).min(r.h);
                        let w = (step * 0.5).max(2.0);
                        let bar = Rect {
                            x: r.x + step * i as f32 + (step - w) / 2.0,
                            y: r.y + (r.h - h) / 2.0,
                            w,
                            h,
                        };
                        canvas.fill(bar, w / 2.0, if *live { LIVE } else { palette.edge }, 1.0);
                    }
                }
                Kind::Button { label, look, .. } => {
                    let states = States {
                        focused: focused && ring,
                        pointed: self.hovered == widget.id,
                        pressed: self.pressed == widget.id,
                    };
                    draw_button(&mut canvas, r, (label, look), states, (palette, scale));
                }
            }
        }
        canvas
    }
}

struct States {
    focused: bool,
    pointed: bool,
    pressed: bool,
}

fn draw_button(
    canvas: &mut Canvas,
    all: Rect,
    (label, look): (&str, &Look),
    states: States,
    (p, scale): (&Palette, f32),
) {
    let States {
        focused,
        pointed,
        pressed,
    } = states;
    let (thin, radius) = (scale.max(1.0), 8.0 * scale);
    let active = if pressed { p.pressed } else { p.selected };
    let pointed = pointed || pressed;
    let surface = if pointed { active } else { p.page };
    let mut ink = p.ink;
    let mut bold = false;
    let mut pad = 14.0 * scale;
    let mut centered = false;
    match look {
        Look::Plain => {
            canvas.fill(all, radius, surface, 1.0);
            canvas.outline(all, radius, thin, p.edge);
            centered = true;
        }
        Look::Keys { active } => {
            canvas.fill(all, radius, surface, 1.0);
            let (width, color) = if *active {
                (2.0 * thin, p.ink)
            } else {
                (thin, p.edge)
            };
            canvas.outline(all, radius, width, color);
            (centered, bold) = (true, true);
        }
        Look::Primary => {
            let alpha = match (pressed, pointed) {
                (true, _) => 0.7,
                (_, true) => 0.85,
                _ => 1.0,
            };
            canvas.fill(all, radius, p.ink, alpha);
            ink = p.page;
            (centered, bold) = (true, true);
        }
        Look::Quiet => {
            if pointed {
                canvas.fill(all, radius, active, 1.0);
            }
            centered = true;
        }
        Look::Page { current } => {
            if *current || pointed {
                canvas.fill(all, radius, active, 1.0);
            }
            bold = *current;
        }
        Look::Choice => {
            canvas.fill(all, radius, surface, 1.0);
            canvas.outline(all, radius, thin, p.edge);
            let (x, y) = (all.x + all.w - 20.0 * scale, all.y + all.h / 2.0);
            let d = 4.0 * scale;
            let tip = (x, y + d / 2.0);
            canvas.line((x - d, y - d / 2.0), tip, 1.6 * scale, p.ink);
            canvas.line(tip, (x + d, y - d / 2.0), 1.6 * scale, p.ink);
        }
        Look::Switch { on } => {
            let (w, h) = (44.0 * scale, 24.0 * scale);
            let track = Rect {
                x: all.x + all.w - w - 4.0 * scale,
                y: all.y + (all.h - h) / 2.0,
                w,
                h,
            };
            canvas.fill(track, h / 2.0, if *on { p.ink } else { p.off }, 1.0);
            let knob = 18.0 * scale;
            let gap = 3.0 * scale;
            let x = if *on {
                track.x + w - knob - gap
            } else {
                track.x + gap
            };
            let knob = Rect {
                x,
                y: track.y + gap,
                w: knob,
                h: knob,
            };
            canvas.fill(knob, knob.w / 2.0, p.page, 1.0);
        }
        Look::Tile {
            note,
            side,
            selected,
        } => {
            canvas.fill(all, 12.0 * scale, surface, 1.0);
            let (width, color) = if *selected {
                (2.0 * thin, p.ink)
            } else {
                (thin, p.line)
            };
            canvas.outline(all, 12.0 * scale, width, color);
            pad = 18.0 * scale;
            let small = Font {
                size: 14.0 * scale,
                bold: false,
            };
            let (side_w, side_h) = measure(side, all.w, small);
            let right = Rect {
                x: all.x + all.w - pad - side_w - 2.0,
                y: all.y + (all.h - side_h) / 2.0,
                w: side_w + 2.0,
                h: side_h,
            };
            canvas.text(side, right, small, p.dim);
            let w = right.x - all.x - 2.0 * pad;
            let title = Rect {
                x: all.x + pad,
                y: all.y + all.h / 2.0 - 21.0 * scale,
                w,
                h: 21.0 * scale,
            };
            canvas.text(
                label,
                title,
                Font {
                    size: 15.0 * scale,
                    bold: true,
                },
                p.ink,
            );
            let below = Rect {
                x: all.x + pad,
                y: all.y + all.h / 2.0 + scale,
                w,
                h: 20.0 * scale,
            };
            canvas.text(note, below, small, p.dim);
        }
    }
    if !matches!(look, Look::Tile { .. } | Look::Switch { .. }) {
        let font = Font {
            size: 15.0 * scale,
            bold,
        };
        let room = match look {
            Look::Choice => all.w - pad - 32.0 * scale,
            _ => all.w - 2.0 * pad.min(8.0 * scale),
        };
        let (w, h) = measure(label, 4000.0, font);
        let w = w.min(room) + 2.0;
        let x = all.x + if centered { (all.w - w) / 2.0 } else { pad };
        canvas.text(
            label,
            Rect {
                x,
                y: all.y + (all.h - h) / 2.0,
                w,
                h,
            },
            font,
            ink,
        );
    }
    if focused {
        let ring = if matches!(look, Look::Primary) {
            p.page
        } else {
            p.ink
        };
        canvas.outline(grown(all, -2.0 * thin), radius - thin, 2.0 * thin, ring);
    }
}

/// Text that arrives while one of our own text boxes has the focus.
pub(crate) fn insert(text: &str) -> bool {
    with(|state| {
        let id = state.focus;
        if !state.active || state.text_box(id).is_none() {
            return false;
        }
        if let Some(text_box) = state.text_box(id) {
            text_box.insert(text);
        }
        state.touch_widget(id);
        true
    })
}

/// The text box of ours that has the keyboard.
pub(crate) fn focused_text_box() -> Option<u32> {
    with(|state| {
        let id = state.focus;
        (state.active && state.text_box(id).is_some()).then_some(id)
    })
}

/// Draws what changed. Returns when the caret does so next.
pub(crate) fn animate(now: Instant) -> Option<Instant> {
    with(|state| {
        let id = state.focus;
        let active = state.active;
        let mut next = None;
        if active && let Some(text_box) = state.text_box(id) {
            let (caret, until) = text_box.caret(now);
            next = until;
            if !desktop::wants_motion() {
                (state.caret, next) = (true, None);
            } else if state.caret != caret {
                state.caret = caret;
                state.touch_widget(id);
            }
        }
        if !state.dirty.is_empty()
            && let Err(e) = state.paint()
        {
            eprintln!("window: {e}");
        }
        next
    })
}

pub(crate) fn on_event(event: &Event) -> bool {
    let window = with(|state| state.window);
    if window == x11rb::NONE {
        return false;
    }
    match event {
        Event::Expose(e) if e.window == window => with(|state| {
            state.dirty.push(Area {
                x: e.x.into(),
                y: e.y.into(),
                w: e.width.into(),
                h: e.height.into(),
            });
        }),
        Event::KeyPress(e) => {
            let Some(press) = keys::read(e) else {
                return true;
            };
            let wish = with(|state| state.key(&press, e.detail));
            if let Err(e) = grant(wish, window) {
                eprintln!("clipboard: {e}");
            }
        }
        Event::KeyRelease(e) => with(|state| {
            state.held_key = None;
            let space = keys::read(e).is_some_and(|p| p.symbol == Keysym::space);
            if space && state.pressed != 0 && state.pressed == state.focus {
                push_event(UiEvent::PanelClick(state.pressed));
                state.press(0);
            }
        }),
        Event::MotionNotify(e) if e.event == window => with(|state| {
            let id = state.at(e.event_x, e.event_y);
            let pressed = state.pressed;
            if let Some((x, y)) = state.inside(pressed, e.event_x, e.event_y)
                && let Some(text_box) = state.text_box(pressed)
            {
                text_box.drag(x, y);
                state.touch_widget(pressed);
            } else {
                state.hover(id);
            }
        }),
        Event::LeaveNotify(e) if e.event == window => with(|state| state.hover(0)),
        Event::ButtonPress(e) if e.event == window => with(|state| {
            let id = state.at(e.event_x, e.event_y);
            match e.detail {
                1 if id != 0 => {
                    state.set_focus(id);
                    state.press(id);
                    let place = state.inside(id, e.event_x, e.event_y);
                    let shift = u16::from(e.state) & 1 != 0;
                    if let Some((x, y)) = place
                        && let Some(text_box) = state.text_box(id)
                    {
                        text_box.press(x, y, shift);
                    }
                }
                4 | 5 => {
                    if let Some(text_box) = state.text_box(id) {
                        text_box.scroll(if e.detail == 4 { -3.0 } else { 3.0 });
                        state.touch_widget(id);
                    }
                }
                _ => {}
            }
        }),
        Event::ButtonRelease(e) if e.event == window && e.detail == 1 => with(|state| {
            let id = state.at(e.event_x, e.event_y);
            let pressed = state.pressed;
            state.press(0);
            if pressed != 0 && id == pressed && state.text_box(id).is_none() {
                push_event(UiEvent::PanelClick(id));
            }
        }),
        // Shortcuts and lists take the keyboard for a moment.
        Event::FocusIn(e) | Event::FocusOut(e)
            if e.event == window
                && !matches!(e.mode, NotifyMode::GRAB | NotifyMode::UNGRAB)
                && e.detail != NotifyDetail::POINTER =>
        {
            let active = matches!(event, Event::FocusIn(_));
            with(|state| state.set_active(active));
            if !active {
                menu::close();
            }
        }
        Event::SelectionNotify(e) if e.requestor == window => {
            if e.property != x11rb::NONE
                && let Some(text) = clipboard::take_text(window)
            {
                insert(&text);
            }
        }
        Event::ClientMessage(e) if e.window == window => {
            let delete = display().is_ok_and(|d| e.data.as_data32()[0] == d.atoms.WM_DELETE_WINDOW);
            if delete {
                push_event(UiEvent::PanelClosed);
            }
        }
        _ => return false,
    }
    true
}

fn grant(wish: Option<Wish>, window: Window) -> Result<()> {
    match wish {
        Some(Wish::Copy(text)) => clipboard::put(&text),
        Some(Wish::Paste) => clipboard::request_text(window),
        None => Ok(()),
    }
}

/// Overlapping areas become one, so that nothing is drawn twice.
fn joined(areas: Vec<Area>) -> Vec<Area> {
    let mut out: Vec<Area> = Vec::new();
    for mut area in areas {
        while let Some(at) = out.iter().position(|o| o.overlaps(area)) {
            area = area.around(out.swap_remove(at));
        }
        out.push(area);
    }
    out
}

fn grown(r: Rect, by: f32) -> Rect {
    Rect {
        x: r.x - by,
        y: r.y - by,
        w: r.w + 2.0 * by,
        h: r.h + 2.0 * by,
    }
}

/// Every pixel that a shape touches.
fn to_pixels(r: Rect) -> Area {
    let (x, y) = (r.x.floor() as i32, r.y.floor() as i32);
    Area {
        x,
        y,
        w: (r.x + r.w).ceil() as i32 - x,
        h: (r.y + r.h).ceil() as i32 - y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_areas_are_drawn_once() {
        let area = |x, w| Area { x, y: 0, w, h: 10 };
        assert_eq!(joined(vec![area(0, 10), area(20, 5)]).len(), 2);
        let one = joined(vec![area(0, 10), area(20, 5), area(8, 14)]);
        assert_eq!(one, [area(0, 25)]);
    }

    #[test]
    fn shapes_are_covered_completely() {
        let r = to_pixels(Rect {
            x: 1.5,
            y: 2.0,
            w: 3.0,
            h: 1.0,
        });
        assert_eq!((r.x, r.y, r.w, r.h), (1, 2, 4, 1));
    }
}
