//! Voxrilo's own menu: the tray menu and the lists in the settings window.
//!
//! Unlike a Windows menu it does not stop the message loop, so the shortcut
//! and a running dictation go on while it is open. The choice arrives as
//! `UiEvent::MenuChosen`. Submenus replace the content in place.
//!
//! Its content is drawn, which screen readers cannot see. While one is running,
//! a normal Windows menu opens instead.

use crate::{
    canvas::{Canvas, Font, Rect, measure},
    overlay::{MARGIN, Theme, present, surface, theme},
    shell::{UiEvent, instance, push_event},
    tray::{MenuItem, native_menu},
};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    sync::Once,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
            VK_LBUTTON, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GUITHREADINFO, GW_HWNDNEXT,
            GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
            GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
            IDC_ARROW, IsIconic, IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassW,
            SPI_GETSCREENREADER, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow,
            SetTimer, ShowWindow, SystemParametersInfoW, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR,
            WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
            WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_POPUP,
        },
    },
};
use windows::core::{BOOL, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("VoxriloMenu");
const WM_DISMISS: u32 = WM_APP;

// Design pixels.
const ROW: f32 = 38.0;
const SEPARATOR: f32 = 11.0;
const PADDING: f32 = 6.0;
const MAX_HEIGHT: f32 = 480.0;
const TEXT_LEFT: f32 = 36.0;

/// A click that closes the menu may land on what opened it, which must not
/// open it again.
const REOPEN_AFTER: Duration = Duration::from_millis(300);

/// Where a menu opens.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Anchor {
    /// What was clicked, in screen pixels.
    pub area: RECT,
    /// Above it rather than below, if there is room.
    pub above: bool,
    /// Design pixels.
    pub width: f32,
    /// The window to return to, if it is ours.
    pub owner: HWND,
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
    window: HWND,
    /// Tells apart what opened it.
    key: u32,
    anchor: Anchor,
    list: List,
    scale: f32,
    /// Last position of the mouse. Windows also reports a move when the menu
    /// appears under a resting mouse.
    mouse: Option<POINT>,
}

thread_local! {
    // Never borrowed across a call that sends messages to the menu.
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static CLOSED: Cell<Option<(u32, Instant)>> = const { Cell::new(None) };
    /// The app that was in front before the menu.
    static BEFORE: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// Opens a menu, or closes it if `key` has just been clicked again.
pub(crate) fn open(key: u32, items: Vec<MenuItem>, anchor: Anchor) -> Result<()> {
    close();
    let just_closed = CLOSED.take();
    if just_closed.is_some_and(|(k, at)| k == key && at.elapsed() < REOPEN_AFTER) {
        return Ok(());
    }
    BEFORE.set(app_in_front());
    if screen_reader_runs() {
        let at = POINT {
            x: anchor.area.left,
            y: if anchor.above {
                anchor.area.top
            } else {
                anchor.area.bottom
            },
        };
        if let Some(id) = native_menu(anchor.owner, &items, at, anchor.above)? {
            push_event(UiEvent::MenuChosen(id));
        }
        return Ok(());
    }
    let window = create(anchor.owner)?;
    let open = Open {
        window,
        key,
        anchor,
        list: List::new(items),
        scale: 1.0,
        mouse: cursor(),
    };
    OPEN.set(Some(open));
    redraw();
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        if !SetForegroundWindow(window).as_bool() || GetForegroundWindow() != window {
            // Losing the focus cannot close it then, so clicks are watched.
            SetTimer(Some(window), 1, 50, None);
        }
    }
    Ok(())
}

/// Replaces the content of the open menu, which keeps its place.
pub fn update_menu(items: Vec<MenuItem>) {
    let changed = OPEN.with_borrow_mut(|open| {
        let list = &mut open.as_mut()?.list;
        list.items = items;
        list.scroll_by(0.0);
        if let Some(Spot::Row(row)) = list.selected
            && row >= list.rows().len()
        {
            list.selected = None;
        }
        Some(())
    });
    if changed.is_some() {
        redraw();
    }
}

/// Closes the menu, if one is open, and returns to the app that was in front,
/// waiting a moment until its text field has the focus.
pub fn leave_menu() {
    if close() {
        return_to_app();
    }
}

/// Brings back the app that was in front before the last menu.
pub fn return_to_app() {
    let before = BEFORE.replace(HWND::default());
    if before.is_invalid() {
        return;
    }
    // SAFETY: fails harmlessly if the window is gone.
    unsafe {
        let _ = SetForegroundWindow(before);
        let until = Instant::now() + Duration::from_millis(100);
        while !(GetForegroundWindow() == before && has_focus(before)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Whether a window or one of its controls has the keyboard focus.
unsafe fn has_focus(window: HWND) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: queries with a correctly sized structure.
    unsafe {
        let thread = GetWindowThreadProcessId(window, None);
        GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndFocus.is_invalid()
    }
}

pub(crate) fn is_open() -> bool {
    OPEN.try_with(|o| o.try_borrow().is_ok_and(|o| o.is_some()))
        .unwrap_or(false)
}

fn close() -> bool {
    let Some(open) = OPEN.take() else {
        return false;
    };
    // SAFETY: created by this thread and destroyed once.
    let _ = unsafe { DestroyWindow(open.window) };
    true
}

fn create(owner: HWND) -> Result<HWND> {
    static REGISTER: Once = Once::new();
    // SAFETY: the class outlives all windows; strings are constants.
    unsafe {
        let instance = instance()?;
        REGISTER.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
        });
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Voxrilo menu"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(instance),
            None,
        )
    }
}

fn redraw() {
    let drawn = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        let (area, scale) = monitor(open.anchor.area);
        open.scale = scale;
        let canvas = draw(&open.list, open.anchor.width, theme(), scale).ok()?;
        Some((
            open.window,
            place(&canvas, &open.anchor, area, scale),
            canvas,
        ))
    });
    if let Some((window, at, canvas)) = drawn
        && let Err(e) = present(window, &canvas, at, 255)
    {
        eprintln!("menu: {}", e.message());
    }
}

/// The free part of the screen at a place, and its scale.
fn monitor(at: RECT) -> (RECT, f32) {
    let at = POINT {
        x: at.left,
        y: at.top,
    };
    // SAFETY: queries with correctly sized structures.
    unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut same) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        (info.rcWork, dpi as f32 / 96.0)
    }
}

/// Top left corner of the window, whose shadow may leave the free area.
fn place(canvas: &Canvas, anchor: &Anchor, area: RECT, scale: f32) -> POINT {
    let margin = (MARGIN * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;
    let (w, h) = (canvas.width - 2 * margin, canvas.height - 2 * margin);
    let (above, below) = (anchor.area.top - gap - h, anchor.area.bottom + gap);
    let fits_above = above >= area.top + gap;
    let fits_below = below + h <= area.bottom - gap;
    let y = if fits_above && (anchor.above || !fits_below) {
        above
    } else {
        below
    };
    let x = (anchor.area.left + anchor.area.right - w) / 2;
    let within = |v: i32, from: i32, to: i32| v.min(to - gap).max(from + gap);
    POINT {
        x: within(x, area.left, area.right - w) - margin,
        y: within(y, area.top, area.bottom - h) - margin,
    }
}

fn draw(list: &List, width: f32, theme: &Theme, scale: f32) -> Result<Canvas> {
    let view = list.view();
    let header = list.header();
    let (mut canvas, shape) = surface(width, header + view + 2.0 * PADDING, theme, scale)?;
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
        )?;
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
            )?;
            right += w + px(8.0);
        }
        let ink = if selectable(item) {
            theme.ink
        } else {
            theme.off
        };
        text(&mut canvas, name, r, (px(TEXT_LEFT), right), normal, ink)?;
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
    Ok(canvas)
}

/// Text on one line in the middle of a row, between two insets.
fn text(
    canvas: &mut Canvas,
    text: &str,
    row: Rect,
    (left, right): (f32, f32),
    font: Font,
    color: crate::canvas::Color,
) -> Result<()> {
    let h = measure(text, 4000.0, font).1;
    let r = Rect {
        x: row.x + left,
        y: row.y + (row.h - h) / 2.0,
        w: row.w - left - right,
        h,
    };
    canvas.text(text, r, font, color)
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_KEYDOWN => key(VIRTUAL_KEY(wparam.0 as u16)),
        WM_CHAR => {
            let letter = char::from_u32(wparam.0 as u32).filter(|c| c.is_alphanumeric());
            if let Some(letter) = letter {
                change(|list| list.find(letter));
            }
        }
        WM_MOUSEMOVE => mouse_moved(lparam),
        WM_LBUTTONUP | WM_RBUTTONUP => {
            if let Some(spot) = spot_at(lparam) {
                activate(spot);
            }
        }
        WM_LBUTTONDOWN => {
            let height = |open: &Open| open.list.header() + open.list.view() + 2.0 * PADDING;
            let outside = OPEN.with_borrow(|open| {
                let open = open.as_ref()?;
                let (x, y) = design(open, lparam);
                let inside =
                    (0.0..open.anchor.width).contains(&x) && (0.0..height(open)).contains(&y);
                (!inside).then_some(())
            });
            if outside.is_some() {
                dismiss(window);
            }
        }
        WM_MOUSEWHEEL => {
            let notches = f32::from((wparam.0 >> 16) as i16) / 120.0;
            change(|list| {
                list.scroll_by(-notches * 3.0 * ROW);
                list.selected = None;
            });
        }
        // Destroying the window has to wait until Windows is done switching.
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF == WA_INACTIVE => {
            // SAFETY: our own window.
            let _ = unsafe { PostMessageW(Some(window), WM_DISMISS, WPARAM(0), LPARAM(0)) };
        }
        WM_DISMISS => dismiss(window),
        WM_TIMER => {
            // SAFETY: plain queries.
            let clicked = unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } < 0;
            if clicked && !under_mouse(window) {
                dismiss(window);
            }
        }
        // SAFETY: forwards the arguments unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Closes the menu because the user turned to something else.
fn dismiss(window: HWND) {
    let key = OPEN.with_borrow(|open| {
        let open = open.as_ref()?;
        (open.window == window).then_some(open.key)
    });
    if let Some(key) = key {
        CLOSED.set(Some((key, Instant::now())));
        close();
    }
}

fn under_mouse(window: HWND) -> bool {
    let mut r = RECT::default();
    // SAFETY: a plain query.
    let known = unsafe { GetWindowRect(window, &mut r) }.is_ok();
    let inside = |p: POINT| (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y);
    known && cursor().is_some_and(inside)
}

fn cursor() -> Option<POINT> {
    let mut at = POINT::default();
    // SAFETY: a plain query.
    unsafe { GetCursorPos(&mut at) }.ok().map(|()| at)
}

/// Design pixels from the corner of the shape.
fn design(open: &Open, lparam: LPARAM) -> (f32, f32) {
    let part = |shift: u32| f32::from((lparam.0 >> shift) as i16) / open.scale - MARGIN;
    (part(0), part(16))
}

fn spot_at(lparam: LPARAM) -> Option<Spot> {
    OPEN.with_borrow(|open| {
        let open = open.as_ref()?;
        let (x, y) = design(open, lparam);
        let inside = (0.0..open.anchor.width).contains(&x);
        inside.then(|| open.list.at(y - PADDING))?
    })
}

fn mouse_moved(lparam: LPARAM) {
    let (spot, now) = (spot_at(lparam), cursor());
    let changed = OPEN.with_borrow_mut(|open| {
        let open = open.as_mut()?;
        if std::mem::replace(&mut open.mouse, now) == now || open.list.selected == spot {
            return None;
        }
        open.list.selected = spot;
        Some(())
    });
    if changed.is_some() {
        redraw();
    }
}

fn change(action: impl FnOnce(&mut List)) {
    let changed = OPEN.with_borrow_mut(|open| {
        action(&mut open.as_mut()?.list);
        Some(())
    });
    if changed.is_some() {
        redraw();
    }
}

fn activate(spot: Spot) {
    let chosen = OPEN.with_borrow_mut(|open| open.as_mut()?.list.activate(spot));
    match chosen {
        Some(id) => {
            close();
            push_event(UiEvent::MenuChosen(id));
        }
        None => redraw(),
    }
}

fn key(key: VIRTUAL_KEY) {
    let selected = OPEN.with_borrow(|open| open.as_ref()?.list.selected);
    match key {
        VK_DOWN | VK_TAB => change(|list| list.step(true)),
        VK_UP => change(|list| list.step(false)),
        VK_HOME => change(|list| {
            list.selected = None;
            list.step(true);
        }),
        VK_END => change(|list| {
            list.selected = None;
            list.step(false);
        }),
        VK_RETURN | VK_SPACE => {
            if let Some(spot) = selected {
                activate(spot);
            }
        }
        VK_RIGHT => change(|list| {
            if let Some(Spot::Row(row)) = selected
                && matches!(list.rows().get(row), Some(MenuItem::Submenu { .. }))
            {
                list.activate(Spot::Row(row));
            }
        }),
        VK_LEFT | VK_BACK => change(|list| {
            list.back();
        }),
        VK_ESCAPE => {
            let went_back = OPEN.with_borrow_mut(|open| Some(open.as_mut()?.list.back()));
            match went_back {
                Some(true) => redraw(),
                Some(false) => leave_menu(),
                None => {}
            }
        }
        _ => {}
    }
}

fn screen_reader_runs() -> bool {
    let mut runs = BOOL(0);
    // SAFETY: the buffer is a BOOL, as this query requires.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some((&raw mut runs).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    runs.as_bool()
}

/// The window in front, or the topmost app if that is the taskbar.
fn app_in_front() -> HWND {
    // SAFETY: plain queries, which fail harmlessly for windows that are gone.
    unsafe {
        let front = GetForegroundWindow();
        if !front.is_invalid() && !is_taskbar(front) {
            return front;
        }
        let mut next = GetTopWindow(None).unwrap_or_default();
        // Bounded, because windows may change places meanwhile.
        for _ in 0..1000 {
            if next.is_invalid() || is_app(next) {
                break;
            }
            next = GetWindow(next, GW_HWNDNEXT).unwrap_or_default();
        }
        next
    }
}

fn class_name(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: Windows keeps to the length of the buffer.
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..len.max(0) as usize])
}

fn is_taskbar(window: HWND) -> bool {
    matches!(
        class_name(window).as_str(),
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
    )
}

unsafe fn is_app(window: HWND) -> bool {
    // SAFETY: as in `app_in_front`; the buffer matches the attribute.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let mut cloaked = 0_u32;
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && cloaked == 0
            && style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0
            && !is_taskbar(window)
            && class_name(window) != "Progman"
    }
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
        let canvas = Canvas::new(300 + 48, 400 + 48).unwrap();
        let area = RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        };
        let corner = |x: i32, y: i32, above: bool| {
            let anchor = Anchor {
                area: RECT {
                    left: x,
                    top: y,
                    right: x,
                    bottom: y,
                },
                above,
                width: 300.0,
                owner: HWND::default(),
            };
            let at = place(&canvas, &anchor, area, 1.0);
            (at.x + 24, at.y + 24)
        };
        assert_eq!(corner(995, 820, true), (696, 396));
        assert_eq!(corner(500, 100, false), (350, 104));
        // No room below, so it opens above.
        assert_eq!(corner(500, 700, false), (350, 296));
        assert_eq!(corner(500, 100, true), (350, 104));
    }
}
