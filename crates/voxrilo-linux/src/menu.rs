//! The lists in the settings window. The tray menu is drawn by the desktop.
//!
//! The choice arrives as `UiEvent::MenuChosen`. Submenus replace the content in
//! place.

use crate::{
    canvas::{Canvas, Font, Rect, measure},
    display::{Area, display},
    error::Result,
    keys,
    overlay::{MARGIN, Theme, surface, theme},
    popup::Popup,
    shell::{UiEvent, push_event},
    tray::{self, MenuItem},
};
use std::{
    cell::RefCell,
    ops::Range,
    thread,
    time::{Duration, Instant},
};
use x11rb::protocol::{
    Event,
    xproto::{ConnectionExt as _, EventMask, GrabMode},
};
use xkeysym::Keysym;

// Design pixels.
const ROW: f32 = 38.0;
const SEPARATOR: f32 = 11.0;
const PADDING: f32 = 6.0;
const MAX_HEIGHT: f32 = 480.0;
const TEXT_LEFT: f32 = 36.0;

/// Where a list opens.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Anchor {
    /// What was clicked, in screen pixels.
    pub area: Area,
    /// Design pixels.
    pub width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// The title of a submenu, which leads back.
    Back,
    Row(usize),
}

/// Which part of which list is shown. Has no window, so it can be tested.
struct List {
    items: Vec<MenuItem>,
    /// Positions of the open submenus.
    path: Vec<usize>,
    selected: Option<Spot>,
    /// Design pixels.
    scroll: f32,
}

impl List {
    fn new(items: Vec<MenuItem>) -> Self {
        let mut list = Self {
            items,
            path: Vec::new(),
            selected: None,
            scroll: 0.0,
        };
        list.select_current();
        list
    }

    fn level(&self) -> (Option<&str>, &[MenuItem]) {
        let (mut title, mut rows) = (None, self.items.as_slice());
        for &at in &self.path {
            if let Some(MenuItem::Submenu { label, items, .. }) = rows.get(at) {
                (title, rows) = (Some(label.as_str()), items.as_slice());
            }
        }
        (title, rows)
    }

    fn rows(&self) -> &[MenuItem] {
        self.level().1
    }

    /// Height of the title of a submenu.
    fn header(&self) -> f32 {
        if self.path.is_empty() {
            0.0
        } else {
            ROW + SEPARATOR
        }
    }

    /// Top and bottom of a row, before scrolling.
    fn extent(&self, row: usize) -> Range<f32> {
        let rows = self.rows();
        let top: f32 = rows[..row].iter().map(height).sum();
        top..top + rows.get(row).map_or(0.0, height)
    }

    fn content(&self) -> f32 {
        self.rows().iter().map(height).sum()
    }

    /// Height of the visible part of the rows.
    fn view(&self) -> f32 {
        self.content().min(MAX_HEIGHT - self.header())
    }

    /// `y` counts from the top of the title or first row.
    fn at(&self, y: f32) -> Option<Spot> {
        let header = self.header();
        if y < 0.0 || y >= header + self.view() {
            return None;
        }
        if y < header {
            return (y < ROW).then_some(Spot::Back);
        }
        let y = y - header + self.scroll;
        let row = (0..self.rows().len()).find(|&i| self.extent(i).contains(&y))?;
        selectable(&self.rows()[row]).then_some(Spot::Row(row))
    }

    fn scroll_by(&mut self, by: f32) {
        let most = (self.content() - self.view()).max(0.0);
        self.scroll = (self.scroll + by).clamp(0.0, most);
    }

    /// Selects the checked row, if any, and shows it.
    fn select_current(&mut self) {
        let checked = |item: &MenuItem| matches!(item, MenuItem::Command { checked: true, .. });
        self.scroll = 0.0;
        self.select(self.rows().iter().position(checked));
    }

    fn select(&mut self, row: Option<usize>) {
        self.selected = row.map(Spot::Row);
        if let Some(row) = row {
            let Range { start, end } = self.extent(row);
            let view = self.view();
            self.scroll = self
                .scroll
                .clamp((end - view).max(0.0), start.max(end - view));
        }
    }

    /// Moves the selection up or down and around the ends.
    fn step(&mut self, forward: bool) {
        let count = self.rows().len();
        let start = match self.selected {
            Some(Spot::Row(row)) => row,
            _ if forward => count.saturating_sub(1),
            _ => 0,
        };
        let next = (1..=count)
            .map(|i| (start + if forward { i } else { count - i }) % count)
            .find(|&row| selectable(&self.rows()[row]));
        self.select(next);
    }

    /// Selects the next row that starts with a letter.
    fn find(&mut self, letter: char) {
        let count = self.rows().len();
        let start = match self.selected {
            Some(Spot::Row(row)) => row + 1,
            _ => 0,
        };
        let starts = |item: &MenuItem| {
            let first = label(item).chars().next();
            first.is_some_and(|c| c.to_lowercase().eq(letter.to_lowercase()))
        };
        let next = (0..count)
            .map(|i| (start + i) % count)
            .find(|&row| selectable(&self.rows()[row]) && starts(&self.rows()[row]));
        if next.is_some() {
            self.select(next);
        }
    }

    /// Leaves a submenu. Returns false at the top.
    fn back(&mut self) -> bool {
        let Some(row) = self.path.pop() else {
            return false;
        };
        self.scroll = 0.0;
        self.select(Some(row));
        true
    }

    /// Opens a submenu, or returns the command to carry out.
    fn activate(&mut self, spot: Spot) -> Option<u32> {
        let Spot::Row(row) = spot else {
            self.back();
            return None;
        };
        match self.rows().get(row)? {
            MenuItem::Command { id, enabled, .. } => return enabled.then_some(*id),
            MenuItem::Submenu { .. } => {
                self.path.push(row);
                self.select_current();
            }
            MenuItem::Separator => {}
        }
        None
    }
}

fn height(item: &MenuItem) -> f32 {
    match item {
        MenuItem::Separator => SEPARATOR,
        _ => ROW,
    }
}

fn selectable(item: &MenuItem) -> bool {
    match item {
        MenuItem::Command { enabled, .. } => *enabled,
        MenuItem::Submenu { .. } => true,
        MenuItem::Separator => false,
    }
}

fn label(item: &MenuItem) -> &str {
    match item {
        MenuItem::Command { label, .. } | MenuItem::Submenu { label, .. } => label,
        MenuItem::Separator => "",
    }
}

struct Open {
    popup: Popup,
    anchor: Anchor,
    list: List,
    scale: f32,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Opens a list. Keys reach it through the window it belongs to.
pub(crate) fn open(items: Vec<MenuItem>, anchor: Anchor) -> Result<()> {
    close();
    let display = display()?;
    let events = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
    let kind = display.atoms._NET_WM_WINDOW_TYPE_DROPDOWN_MENU;
    let mut open = Open {
        popup: Popup::new(kind, events)?,
        anchor,
        list: List::new(items),
        scale: 1.0,
    };
    open.draw()?;
    // Clicks elsewhere arrive here too, and close it.
    let grab = display.conn.grab_pointer(
        false,
        open.popup.window,
        events,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
        x11rb::NONE,
        x11rb::NONE,
        x11rb::CURRENT_TIME,
    )?;
    grab.reply()?;
    OPEN.set(Some(open));
    Ok(())
}

/// Replaces the content of the open list, or of the tray menu.
pub fn update_menu(items: Vec<MenuItem>) {
    if is_open() {
        change(|list| {
            list.items = items;
            list.scroll_by(0.0);
            if let Some(Spot::Row(row)) = list.selected
                && row >= list.rows().len()
            {
                list.selected = None;
            }
        });
    } else {
        tray::publish(items);
    }
}

/// Closes the list, if one is open.
pub fn leave_menu() {
    close();
}

/// Waits a moment until the app that was in front before the tray menu has the
/// keyboard focus again.
pub fn return_to_app() {
    let Ok(display) = display() else { return };
    let until = Instant::now() + Duration::from_millis(250);
    while Instant::now() < until {
        // The desktop closes its menu while this waits.
        thread::sleep(Duration::from_millis(10));
        let focus = display.conn.get_input_focus().ok();
        let focus = focus.and_then(|c| c.reply().ok()).map(|r| r.focus);
        // 0 is no window and 1 is whatever the pointer is on.
        if !crate::on_wayland() && focus.is_some_and(|f| f > 1) && display.active_window().is_some()
        {
            return;
        }
    }
}

pub(crate) fn is_open() -> bool {
    OPEN.with_borrow(Option::is_some)
}

pub(crate) fn close() {
    if OPEN.take().is_some()
        && let Ok(display) = display()
    {
        let _ = display.conn.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = display.flush();
    }
}

impl Open {
    fn draw(&mut self) -> Result<()> {
        let display = display()?;
        let anchor = self.anchor.area;
        let area = display.free_area(Some((anchor.x + anchor.w / 2, anchor.y)));
        self.scale = display.scale();
        let canvas = draw(&self.list, self.anchor.width, theme(), self.scale);
        let at = place(&canvas, &self.anchor, area, self.scale);
        self.popup.show(canvas, at, 1.0)
    }

    /// Design pixels from the corner of the shape. `None` outside.
    fn design(&self, x: i16, y: i16) -> Option<f32> {
        let part = |v: i16| f32::from(v) / self.scale - MARGIN;
        let height = self.list.header() + self.list.view() + 2.0 * PADDING;
        let inside =
            (0.0..self.anchor.width).contains(&part(x)) && (0.0..height).contains(&part(y));
        inside.then(|| part(y))
    }

    fn spot(&self, x: i16, y: i16) -> Option<Spot> {
        self.list.at(self.design(x, y)? - PADDING)
    }
}

fn change(action: impl FnOnce(&mut List)) {
    OPEN.with_borrow_mut(|open| {
        if let Some(open) = open {
            action(&mut open.list);
            if let Err(e) = open.draw() {
                eprintln!("list: {e}");
            }
        }
    });
}

fn activate(spot: Spot) {
    let mut chosen = None;
    change(|list| chosen = list.activate(spot));
    if let Some(id) = chosen {
        close();
        push_event(UiEvent::MenuChosen(id));
    }
}

pub(crate) fn on_event(event: &Event) -> bool {
    let Some(window) = OPEN.with_borrow(|open| open.as_ref().map(|o| o.popup.window)) else {
        return false;
    };
    let spot = |x, y| OPEN.with_borrow(|open| open.as_ref()?.spot(x, y));
    match event {
        Event::KeyPress(e) => {
            if let Some(press) = keys::read(e) {
                key(press.symbol, press.character);
            }
        }
        Event::KeyRelease(_) => {}
        Event::MotionNotify(e) if e.event == window => {
            let spot = spot(e.event_x, e.event_y);
            let selected = OPEN.with_borrow(|open| open.as_ref()?.list.selected);
            if spot != selected {
                change(|list| list.selected = spot);
            }
        }
        Event::ButtonPress(e) if e.event == window => match e.detail {
            4 | 5 => change(|list| {
                list.scroll_by(if e.detail == 4 { -3.0 } else { 3.0 } * ROW);
                list.selected = None;
            }),
            1..=3 => {
                let inside = OPEN.with_borrow(|open| {
                    Some(open.as_ref()?.design(e.event_x, e.event_y).is_some())
                });
                if inside == Some(false) {
                    close();
                }
            }
            _ => {}
        },
        Event::ButtonRelease(e) if e.event == window => {
            if matches!(e.detail, 1 | 3)
                && let Some(spot) = spot(e.event_x, e.event_y)
            {
                activate(spot);
            }
        }
        Event::Expose(e) if e.window == window => OPEN.with_borrow(|open| {
            if let Some(open) = open {
                let _ = open.popup.draw(1.0);
            }
        }),
        _ => return false,
    }
    true
}

fn key(symbol: Keysym, character: Option<char>) {
    let selected = OPEN.with_borrow(|open| open.as_ref()?.list.selected);
    match symbol {
        Keysym::Down | Keysym::KP_Down | Keysym::Tab => change(|list| list.step(true)),
        Keysym::Up | Keysym::KP_Up | Keysym::ISO_Left_Tab => change(|list| list.step(false)),
        Keysym::Home | Keysym::KP_Home => change(|list| {
            list.selected = None;
            list.step(true);
        }),
        Keysym::End | Keysym::KP_End => change(|list| {
            list.selected = None;
            list.step(false);
        }),
        Keysym::Return | Keysym::KP_Enter | Keysym::space => {
            if let Some(spot) = selected {
                activate(spot);
            }
        }
        Keysym::Right | Keysym::KP_Right => change(|list| {
            if let Some(Spot::Row(row)) = selected
                && matches!(list.rows().get(row), Some(MenuItem::Submenu { .. }))
            {
                list.activate(Spot::Row(row));
            }
        }),
        Keysym::Left | Keysym::KP_Left | Keysym::BackSpace => change(|list| {
            list.back();
        }),
        Keysym::Escape => {
            let mut went_back = false;
            change(|list| went_back = list.back());
            if !went_back {
                close();
            }
        }
        _ => {
            if let Some(letter) = character.filter(|c| c.is_alphanumeric()) {
                change(|list| list.find(letter));
            }
        }
    }
}

/// Top left corner of the window, whose shadow may leave the free area.
fn place(canvas: &Canvas, anchor: &Anchor, area: Area, scale: f32) -> (i32, i32) {
    let margin = (MARGIN * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;
    let (w, h) = (canvas.width - 2 * margin, canvas.height - 2 * margin);
    let (above, below) = (anchor.area.y - gap - h, anchor.area.y + anchor.area.h + gap);
    let fits_above = above >= area.y + gap;
    let fits_below = below + h <= area.y + area.h - gap;
    let y = if fits_above && !fits_below {
        above
    } else {
        below
    };
    let x = anchor.area.x + (anchor.area.w - w) / 2;
    let within = |v: i32, from: i32, to: i32| v.min(to - gap).max(from + gap);
    (
        within(x, area.x, area.x + area.w - w) - margin,
        within(y, area.y, area.y + area.h - h) - margin,
    )
}

fn draw(list: &List, width: f32, theme: &Theme, scale: f32) -> Canvas {
    let view = list.view();
    let header = list.header();
    let (mut canvas, shape) = surface(width, header + view + 2.0 * PADDING, theme, scale);
    let px = |v: f32| v * scale;
    let normal = Font {
        size: px(15.0),
        bold: false,
    };
    let (left, top) = (shape.x + px(PADDING), shape.y + px(PADDING));
    let row_width = shape.w - 2.0 * px(PADDING);
    let row = |y: f32| Rect {
        x: left,
        y: top + px(y),
        w: row_width,
        h: px(ROW),
    };
    let chevron = |canvas: &mut Canvas, r: Rect, x: f32, right: bool| {
        let (x, y) = (r.x + x, r.y + r.h / 2.0);
        let (d, tip) = (px(4.0), if right { px(4.0) } else { px(-4.0) });
        let (start, end) = (x - tip / 2.0, x + tip / 2.0);
        canvas.line((start, y - d), (end, y), px(1.5), theme.dim);
        canvas.line((end, y), (start, y + d), px(1.5), theme.dim);
    };
    let line = |canvas: &mut Canvas, y: f32| {
        let r = Rect {
            x: left + px(10.0),
            y: (top + px(y + SEPARATOR / 2.0)).round(),
            w: row_width - px(20.0),
            h: scale.round().max(1.0),
        };
        canvas.fill(r, 0.0, theme.line, 1.0);
    };
    let (title, rows) = list.level();
    if let Some(title) = title {
        let r = row(0.0);
        if list.selected == Some(Spot::Back) {
            canvas.fill(r, px(8.0), theme.hover, 1.0);
        }
        chevron(&mut canvas, r, px(19.0), false);
        let bold = Font {
            bold: true,
            ..normal
        };
        text(
            &mut canvas,
            title,
            r,
            (px(TEXT_LEFT), px(10.0)),
            bold,
            theme.ink,
        );
        line(&mut canvas, ROW);
    }
    canvas.clip_rows(top + px(header), top + px(header + view));
    for (i, item) in rows.iter().enumerate() {
        let extent = list.extent(i);
        let y = extent.start - list.scroll;
        if y + (extent.end - extent.start) <= 0.0 || y >= view {
            continue;
        }
        let r = row(header + y);
        if list.selected == Some(Spot::Row(i)) {
            canvas.fill(r, px(8.0), theme.hover, 1.0);
        }
        let (name, side, more) = match item {
            MenuItem::Separator => {
                line(&mut canvas, header + y);
                continue;
            }
            MenuItem::Command { label, checked, .. } => {
                if *checked {
                    let (x, y) = (r.x + px(18.0), r.y + r.h / 2.0);
                    let bend = (x - px(1.5), y + px(4.0));
                    canvas.line((x - px(5.5), y), bend, px(1.8), theme.ink);
                    canvas.line(bend, (x + px(5.5), y - px(4.0)), px(1.8), theme.ink);
                }
                let (name, side) = label.split_once('\t').unwrap_or((label, ""));
                (name, side, false)
            }
            MenuItem::Submenu { label, value, .. } => (label.as_str(), value.as_str(), true),
        };
        let mut right = px(12.0);
        if more {
            chevron(&mut canvas, r, r.w - px(16.0), true);
            right += px(16.0);
        }
        let small = Font {
            size: px(14.0),
            bold: false,
        };
        let name_width = measure(name, row_width, normal).0;
        if !side.is_empty() {
            // The name goes first; what is left belongs to the value.
            let room = r.w - px(TEXT_LEFT + 14.0) - name_width - right;
            let w = measure(side, 4000.0, small).0.min(room.max(0.0)) + 2.0;
            text(
                &mut canvas,
                side,
                r,
                (r.w - right - w, right - 2.0),
                small,
                theme.dim,
            );
            right += w + px(8.0);
        }
        let ink = if selectable(item) {
            theme.ink
        } else {
            theme.off
        };
        text(&mut canvas, name, r, (px(TEXT_LEFT), right), normal, ink);
    }
    if list.content() > view {
        let track = px(view);
        let h = track * view / list.content();
        let thumb = Rect {
            x: shape.x + shape.w - px(5.0),
            y: top + px(header) + (track * list.scroll / list.content()),
            w: px(3.0),
            h,
        };
        canvas.fill(thumb, px(1.5), theme.off, 1.0);
    }
    canvas
}

/// Text on one line in the middle of a row, between two insets.
fn text(
    canvas: &mut Canvas,
    text: &str,
    row: Rect,
    (left, right): (f32, f32),
    font: Font,
    color: crate::canvas::Color,
) {
    let h = measure(text, 4000.0, font).1;
    let r = Rect {
        x: row.x + left,
        y: row.y + (row.h - h) / 2.0,
        w: row.w - left - right,
        h,
    };
    canvas.text(text, r, font, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(id: u32, label: &str) -> MenuItem {
        MenuItem::Command {
            id,
            label: label.into(),
            checked: false,
            enabled: id != 0,
        }
    }

    fn list() -> List {
        let many = (100..150).map(|i| MenuItem::Command {
            id: i,
            label: format!("Entry {i}"),
            checked: i == 140,
            enabled: true,
        });
        List::new(vec![
            command(1, "Start"),
            MenuItem::Separator,
            command(0, "Disabled"),
            MenuItem::Submenu {
                label: "Many".into(),
                value: String::new(),
                items: many.collect(),
            },
            command(2, "Quit"),
        ])
    }

    #[test]
    fn arrows_skip_what_cannot_be_chosen_and_go_around() {
        let mut list = list();
        let mut seen = Vec::new();
        for _ in 0..4 {
            list.step(true);
            seen.push(list.selected);
        }
        assert_eq!(seen, [0, 3, 4, 0].map(|i| Some(Spot::Row(i))));
        list.step(false);
        assert_eq!(list.selected, Some(Spot::Row(4)));
        list.find('m');
        assert_eq!(list.selected, Some(Spot::Row(3)));
    }

    #[test]
    fn a_submenu_shows_its_current_entry_and_leads_back() {
        let mut list = list();
        assert_eq!(list.activate(Spot::Row(3)), None);
        assert_eq!(list.level().0, Some("Many"));
        assert_eq!(list.selected, Some(Spot::Row(40)));
        let row = list.extent(40);
        assert!(row.start >= list.scroll && row.end <= list.scroll + list.view());
        assert_eq!(list.activate(Spot::Row(40)), Some(140));
        assert_eq!(list.at(5.0), Some(Spot::Back));
        list.activate(Spot::Back);
        assert_eq!(list.selected, Some(Spot::Row(3)));
        assert!(!list.back());
    }

    #[test]
    fn the_mouse_finds_the_row_it_points_at() {
        let mut list = list();
        assert_eq!(list.at(1.0), Some(Spot::Row(0)));
        assert_eq!(list.at(ROW + 1.0), None, "separator");
        assert_eq!(list.at(ROW + SEPARATOR + 1.0), None, "disabled");
        assert_eq!(list.at(2.0 * ROW + SEPARATOR + 1.0), Some(Spot::Row(3)));
        assert_eq!(list.at(1000.0), None);
        assert_eq!(list.activate(Spot::Row(2)), None);
        list.activate(Spot::Row(3));
        list.scroll_by(-10_000.0);
        assert_eq!(list.at(list.header() + 1.0), Some(Spot::Row(0)));
        list.scroll_by(10_000.0);
        assert_eq!(list.at(MAX_HEIGHT - 1.0), Some(Spot::Row(49)));
    }

    #[test]
    fn it_stays_on_the_screen() {
        let canvas = Canvas::new(300 + 48, 400 + 48);
        let area = |x, y, w, h| Area { x, y, w, h };
        let corner = |x: i32, y: i32| {
            let anchor = Anchor {
                area: area(x, y, 0, 0),
                width: 300.0,
            };
            let at = place(&canvas, &anchor, area(0, 0, 1000, 800), 1.0);
            (at.0 + 24, at.1 + 24)
        };
        assert_eq!(corner(995, 820), (696, 396));
        assert_eq!(corner(500, 100), (350, 104));
        // No room below, so it opens above.
        assert_eq!(corner(500, 700), (350, 296));
    }
}
