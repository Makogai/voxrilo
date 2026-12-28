//! The settings and setup window.
//!
//! Buttons and text boxes are real Windows controls, so Tab, Space and screen
//! readers work as anywhere else. Only their look is drawn here. The app hands
//! over a flat list of widgets; controls keep their identity by id, so an
//! update does not lose the keyboard focus.

use crate::{
    canvas::{Canvas, Color, Font, Rect, measure},
    menu::{self, Anchor},
    overlay::apps_use_light_theme,
    shell::{UiEvent, instance, push_event},
    tray::MenuItem,
    wide,
};
use std::{cell::RefCell, sync::Once};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::{
            BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen,
            CreateFontW, DC_BRUSH, DEFAULT_CHARSET, DeleteObject, EndPaint, GetMonitorInfoW,
            GetStockObject, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
            MonitorFromPoint, OUT_DEFAULT_PRECIS, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_UPDATENOW,
            RedrawWindow, SRCCOPY, SetBkColor, SetDCBrushColor, SetTextColor,
        },
    },
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, WM_MOUSELEAVE},
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{
            GetFocus, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            BN_DOUBLECLICKED, BS_OWNERDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
            EN_KILLFOCUS, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GWLP_ID, GetClientRect,
            GetDlgCtrlID, GetWindowTextLengthW, GetWindowTextW, HWND_TOP, IDC_ARROW, IsChild,
            IsDialogMessageW, LoadCursorW, MSG, RegisterClassW, SW_HIDE, SW_SHOWNORMAL,
            SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOMOVE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW,
            SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
            UIS_SET, UISF_HIDEFOCUS, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE,
            WM_CHANGEUISTATE, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DPICHANGED,
            WM_DRAWITEM, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_NCACTIVATE,
            WM_PAINT, WM_SETFOCUS, WM_SETFONT, WM_SETREDRAW, WM_SYSCHAR, WM_SYSKEYDOWN,
            WM_SYSKEYUP, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT,
            WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP,
        },
    },
};
use windows::core::{PCWSTR, Result, w};

const CLASS: PCWSTR = w!("VoxriloPanel");
/// Used only while the microphone is open.
const LIVE: Color = Color(0x00FF_5B2E);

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
        /// Read out by screen readers.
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

/// What the window procedure needs. Never borrowed across a call that sends
/// messages, because those arrive in the window procedure at once.
struct State {
    window: HWND,
    scale: f32,
    light: bool,
    widgets: Vec<Widget>,
    /// The control under the mouse.
    hovered: HWND,
    /// Has the keyboard focus again when the window comes back to the front.
    last_focus: HWND,
    reading_keys: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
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

    /// The color behind a widget.
    fn backdrop(&self, r: Rect) -> Color {
        let shaded = self.widgets.iter().any(|w| {
            matches!(w.kind, Kind::Surface { .. })
                && w.rect.x <= r.x
                && w.rect.y <= r.y
                && w.rect.x + w.rect.w >= r.x + r.w
                && w.rect.y + w.rect.h >= r.y + r.h
        });
        if shaded {
            self.palette().side
        } else {
            self.palette().page
        }
    }
}

pub struct Panel {
    window: HWND,
    controls: Vec<Control>,
    /// Hidden buttons for later.
    spare: Vec<HWND>,
    font: HFONT,
    font_scale: f32,
}

impl Panel {
    /// Only one panel can be open at a time.
    pub fn new(title: &str) -> Result<Self> {
        static REGISTER: Once = Once::new();
        let title = wide(title);
        // SAFETY: the class outlives all windows; strings are NUL-terminated.
        let window = unsafe {
            let instance = instance()?;
            REGISTER.call_once(|| {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance,
                    lpszClassName: CLASS,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    // Resource 1 is the program icon.
                    hIcon: windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                        Some(instance),
                        PCWSTR(std::ptr::without_provenance(1)),
                    )
                    .unwrap_or_default(),
                    ..Default::default()
                };
                RegisterClassW(&class);
            });
            CreateWindowExW(
                WS_EX_CONTROLPARENT,
                CLASS,
                PCWSTR(title.as_ptr()),
                style(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        STATE.set(Some(State {
            window,
            scale: 1.0,
            light: true,
            widgets: Vec::new(),
            hovered: HWND::default(),
            last_focus: HWND::default(),
            reading_keys: false,
        }));
        Ok(Self {
            window,
            controls: Vec::new(),
            spare: Vec::new(),
            font: HFONT::default(),
            font_scale: 0.0,
        })
    }

    /// Replaces the content. `size` is the inner size in design pixels.
    pub fn show(&mut self, size: (f32, f32), widgets: Vec<Widget>) -> Result<()> {
        let first = self.controls.is_empty();
        if first {
            // Focus rings appear with the first use of the keyboard.
            let hide = WPARAM((UISF_HIDEFOCUS << 16 | UIS_SET) as usize);
            // SAFETY: our own window.
            unsafe { SendMessageW(self.window, WM_CHANGEUISTATE, Some(hide), None) };
            self.center()?;
        }
        // SAFETY: our own window throughout; structures are correctly sized.
        let scale = unsafe { GetDpiForWindow(self.window) } as f32 / 96.0;
        let light = apps_use_light_theme();
        let before = STATE.with_borrow_mut(|state| {
            let state = state.as_mut()?;
            let same_look = !first && state.scale == scale && state.light == light;
            state.scale = scale;
            state.light = light;
            let old = std::mem::replace(&mut state.widgets, widgets.clone());
            same_look.then_some(old)
        });
        // Only what changed is drawn again.
        let redraw = Redraw(before);
        let page_changed = redraw.page(&widgets);
        self.resize(size, scale, first)?;
        self.update_font(scale);
        self.update_controls(&widgets, scale, redraw)?;
        // SAFETY: as above.
        unsafe {
            let dark = windows::core::BOOL::from(!light);
            let _ = DwmSetWindowAttribute(
                self.window,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of_val(&dark) as u32,
            );
            if page_changed {
                let _ = InvalidateRect(Some(self.window), None, false);
            }
            if first {
                let _ = ShowWindow(self.window, SW_SHOWNORMAL);
                let _ = SetForegroundWindow(self.window);
            }
            // The focused control may just have gone.
            let focus = GetFocus();
            let ours = IsChild(self.window, focus).as_bool();
            if (first || focus == self.window || (focus.is_invalid() && !ours))
                && let Some(control) = self.controls.first()
            {
                let _ = SetFocus(Some(control.window));
            }
            // All at once, so that no half-changed page is seen.
            let _ = RedrawWindow(
                Some(self.window),
                None,
                None,
                RDW_UPDATENOW | RDW_ALLCHILDREN,
            );
        }
        Ok(())
    }

    pub fn bring_to_front(&self) {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(self.window);
        }
    }

    pub fn focus(&self, id: u32) {
        if let Some(control) = self.controls.iter().find(|c| c.id == id) {
            // SAFETY: our own control.
            let _ = unsafe { SetFocus(Some(control.window)) };
        }
    }

    /// Redraws only the meter.
    pub fn set_levels(&self, new: &[f32]) {
        let area = STATE.with_borrow_mut(|state| {
            let state = state.as_mut()?;
            let meter = state.widgets.iter_mut().find_map(|w| match &mut w.kind {
                Kind::Meter { levels, live } => {
                    levels.clear();
                    levels.extend_from_slice(new);
                    *live = true;
                    Some(w.rect)
                }
                _ => None,
            })?;
            Some(to_pixels(state.scaled(meter)))
        });
        if let Some(area) = area {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(self.window), Some(&area), false) };
        }
    }

    /// While on, key presses arrive as `UiEvent::PanelKeys`.
    pub fn read_keys(&self, on: bool) {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.reading_keys = on;
            }
        });
    }

    /// The content of a text box, with `\n` line ends.
    pub fn text(&self, id: u32) -> Option<String> {
        let control = self.controls.iter().find(|c| c.id == id)?.window;
        // SAFETY: the buffer has room for the text and its terminator.
        unsafe {
            let mut buffer = vec![0; GetWindowTextLengthW(control) as usize + 1];
            let len = GetWindowTextW(control, &mut buffer) as usize;
            Some(String::from_utf16_lossy(&buffer[..len]).replace("\r\n", "\n"))
        }
    }

    /// Opens a list below a button.
    pub fn open_list(&self, id: u32, items: Vec<MenuItem>) -> Result<()> {
        let found = STATE.with_borrow(|state| {
            let state = state.as_ref()?;
            let widget = state.widgets.iter().find(|w| w.id == id)?;
            Some((to_pixels(state.scaled(widget.rect)), widget.rect.w))
        });
        let Some((r, width)) = found else {
            return Ok(());
        };
        let mut at = POINT {
            x: r.left,
            y: r.top,
        };
        // SAFETY: our own window.
        let _ = unsafe { ClientToScreen(self.window, &mut at) };
        let area = RECT {
            left: at.x,
            top: at.y,
            right: at.x + r.right - r.left,
            bottom: at.y + r.bottom - r.top,
        };
        let anchor = Anchor {
            area,
            above: false,
            width: width.max(220.0),
            owner: self.window,
        };
        menu::open(id, items, anchor)
    }

    fn center(&self) -> Result<()> {
        // SAFETY: a query with a correctly sized structure, then our own window.
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            // On the right monitor first, so that its scale applies.
            let (x, y) = (info.rcWork.left, info.rcWork.top);
            SetWindowPos(self.window, None, x, y, 0, 0, SWP_NOZORDER | SWP_NOACTIVATE)
        }
    }

    fn resize(&self, size: (f32, f32), scale: f32, center: bool) -> Result<()> {
        let mut outer = RECT {
            right: (size.0 * scale).round() as i32,
            bottom: (size.1 * scale).round() as i32,
            ..Default::default()
        };
        // SAFETY: as in `center`.
        unsafe {
            let dpi = (scale * 96.0).round() as u32;
            AdjustWindowRectExForDpi(&mut outer, style(), false, WS_EX_CONTROLPARENT, dpi)?;
            let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let mut at = POINT::default();
            if center {
                let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(monitor, &mut info);
                let area = info.rcWork;
                at.x = area.left + ((area.right - area.left - w) / 2).max(0);
                at.y = area.top + ((area.bottom - area.top - h) / 2).max(0);
            } else {
                flags |= SWP_NOMOVE;
            }
            SetWindowPos(self.window, None, at.x, at.y, w, h, flags)
        }
    }

    fn update_font(&mut self, scale: f32) {
        if self.font_scale == scale {
            return;
        }
        let old = self.font;
        // SAFETY: constant strings.
        self.font = unsafe {
            CreateFontW(
                -((16.0 * scale).round() as i32),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI Variable Text"),
            )
        };
        self.font_scale = scale;
        for control in &self.controls {
            self.set_font(control.window);
        }
        if !old.is_invalid() {
            // SAFETY: no control uses it any more.
            let _ = unsafe { DeleteObject(old.into()) };
        }
    }

    fn set_font(&self, control: HWND) {
        // SAFETY: our own control; the font lives until `self` is dropped.
        unsafe {
            SendMessageW(
                control,
                WM_SETFONT,
                Some(WPARAM(self.font.0 as usize)),
                Some(LPARAM(1)),
            )
        };
    }

    /// Creating and destroying controls is slow, so buttons are used again for
    /// other widgets, and only what differs is changed.
    fn update_controls(&mut self, widgets: &[Widget], scale: f32, redraw: Redraw) -> Result<()> {
        let mut old = std::mem::take(&mut self.controls);
        // SAFETY: a plain query.
        let focus = unsafe { GetFocus() };
        let wanted = |id: u32| widgets.iter().any(|w| w.id == id);
        let mut before = HWND_TOP;
        for widget in widgets {
            let (is_button, text, inset) = match &widget.kind {
                Kind::Button { name, .. } => (true, name.as_str(), 0.0),
                Kind::TextBox { text } => (false, text.as_str(), 10.0),
                _ => continue,
            };
            let r = widget.rect;
            let area = to_pixels(Rect {
                x: (r.x + inset) * scale,
                y: (r.y + inset) * scale,
                w: (r.w - 2.0 * inset) * scale,
                h: (r.h - 2.0 * inset) * scale,
            });
            // The focus must not end up on something else.
            let free = |c: &Control| c.is_button && !wanted(c.id) && c.window != focus;
            let same = old.iter().position(|c| c.id == widget.id);
            let found = same.or_else(|| old.iter().position(free).filter(|_| is_button));
            let mut control = match found {
                // Keeps the order of the rest.
                Some(at) => old.remove(at),
                None => match self.spare.pop_if(|_| is_button) {
                    Some(window) => Control::new(window, true),
                    None => self.create_control(is_button, text)?,
                },
            };
            let window = control.window;
            let renamed = control.id != widget.id;
            // SAFETY: our own control; the text is NUL-terminated.
            unsafe {
                if renamed {
                    SetWindowLongPtrW(window, GWLP_ID, widget.id as isize);
                }
                if is_button && control.name != text {
                    // Without the redraw this would cause at once.
                    SendMessageW(window, WM_SETREDRAW, Some(WPARAM(0)), None);
                    let _ = SetWindowTextW(window, PCWSTR(wide(text).as_ptr()));
                    SendMessageW(window, WM_SETREDRAW, Some(WPARAM(1)), None);
                }
                // The order decides where Tab goes next.
                if control.area != area || control.before != before {
                    let (w, h) = (area.right - area.left, area.bottom - area.top);
                    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOCOPYBITS;
                    SetWindowPos(window, Some(before), area.left, area.top, w, h, flags)?;
                }
                if renamed || redraw.needs(widget) {
                    let _ = InvalidateRect(Some(window), None, false);
                }
            }
            control.id = widget.id;
            control.name = text.to_owned();
            control.area = area;
            control.before = before;
            before = window;
            self.controls.push(control);
        }
        for control in old {
            // SAFETY: created by this thread; text boxes are destroyed once.
            unsafe {
                if control.is_button && control.window != focus {
                    let _ = ShowWindow(control.window, SW_HIDE);
                    self.spare.push(control.window);
                } else {
                    let _ = DestroyWindow(control.window);
                }
            }
        }
        Ok(())
    }

    fn create_control(&self, is_button: bool, text: &str) -> Result<Control> {
        let (class, style) = if is_button {
            (w!("BUTTON"), BS_OWNERDRAW)
        } else {
            (w!("EDIT"), ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN)
        };
        let text = wide(&text.replace('\n', "\r\n"));
        // SAFETY: the text is NUL-terminated and copied by Windows.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR(text.as_ptr()),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(style as u32),
                0,
                0,
                0,
                0,
                Some(self.window),
                None,
                None,
                None,
            )?
        };
        self.set_font(window);
        Ok(Control::new(window, is_button))
    }
}

struct Control {
    id: u32,
    window: HWND,
    is_button: bool,
    name: String,
    area: RECT,
    /// The control in front of it in the Tab order.
    before: HWND,
}

impl Control {
    fn new(window: HWND, is_button: bool) -> Self {
        Self {
            id: 0,
            window,
            is_button,
            name: String::new(),
            area: RECT::default(),
            before: HWND::default(),
        }
    }
}

/// The widgets shown until now, if they still look right.
struct Redraw(Option<Vec<Widget>>);

impl Redraw {
    fn needs(&self, widget: &Widget) -> bool {
        !self.0.as_ref().is_some_and(|old| old.contains(widget))
    }

    /// Whether anything besides the controls differs.
    fn page(&self, widgets: &[Widget]) -> bool {
        fn drawn(widgets: &[Widget]) -> impl Iterator<Item = &Widget> {
            let control = |w: &&Widget| !matches!(w.kind, Kind::Button { .. });
            widgets.iter().filter(control)
        }
        !self
            .0
            .as_ref()
            .is_some_and(|old| drawn(old).eq(drawn(widgets)))
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        STATE.set(None);
        // SAFETY: created by this thread; the children go with it.
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = DeleteObject(self.font.into());
        }
    }
}

fn style() -> WINDOW_STYLE {
    WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN
}

/// Sees every message before it is dispatched; returns whether it is done with.
pub(crate) fn filter(message: &MSG) -> bool {
    let Some((window, reading_keys, hovered)) =
        STATE.with_borrow(|s| s.as_ref().map(|s| (s.window, s.reading_keys, s.hovered)))
    else {
        return false;
    };
    // SAFETY: plain queries and calls on our own windows.
    unsafe {
        if message.hwnd != window && !IsChild(window, message.hwnd).as_bool() {
            return false;
        }
        match message.message {
            WM_MOUSEMOVE if message.hwnd != hovered => {
                hover(message.hwnd, hovered);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: message.hwnd,
                    ..Default::default()
                };
                let _ = TrackMouseEvent(&mut track);
            }
            WM_MOUSELEAVE if message.hwnd == hovered => hover(HWND::default(), hovered),
            WM_KEYDOWN | WM_SYSKEYDOWN if reading_keys => {
                let down = |key: u16| GetKeyState(key.into()) < 0;
                push_event(UiEvent::PanelKeys {
                    key: message.wParam.0 as u16,
                    ctrl: down(VK_CONTROL.0),
                    alt: down(VK_MENU.0),
                    shift: down(VK_SHIFT.0),
                    win: down(VK_LWIN.0) || down(VK_RWIN.0),
                });
                return true;
            }
            WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR if reading_keys => return true,
            _ => {}
        }
        IsDialogMessageW(window, message).as_bool()
    }
}

fn hover(now: HWND, before: HWND) {
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            state.hovered = now;
        }
    });
    for window in [now, before] {
        if !window.is_invalid() {
            // SAFETY: fails harmlessly if the control is gone.
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
    }
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => push_event(UiEvent::PanelClosed),
        WM_COMMAND => {
            let (id, code) = (wparam.0 as u32 & 0xFFFF, wparam.0 as u32 >> 16);
            match (id, code) {
                // Enter and Escape, translated by the dialog keyboard handling.
                (1, _) if lparam.0 == 0 => {
                    // SAFETY: plain queries.
                    let focused = unsafe { GetDlgCtrlID(GetFocus()) };
                    if focused >= 10 {
                        push_event(UiEvent::PanelClick(focused as u32));
                    }
                }
                (2, _) if lparam.0 == 0 => push_event(UiEvent::PanelClosed),
                // The second of two quick clicks arrives as a double click.
                (id, 0 | BN_DOUBLECLICKED) if id >= 10 => push_event(UiEvent::PanelClick(id)),
                (id, EN_KILLFOCUS) => push_event(UiEvent::PanelEdited(id)),
                _ => {}
            }
        }
        WM_DPICHANGED => push_event(UiEvent::PanelRescaled),
        // The title bar stays lit while one of its lists is open.
        WM_NCACTIVATE if wparam.0 == 0 && menu::is_open() => {
            // SAFETY: only the state to draw differs.
            return unsafe { DefWindowProcW(window, message, WPARAM(1), lparam) };
        }
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF == WA_INACTIVE => {
            // SAFETY: plain queries.
            let focus = unsafe { GetFocus() };
            // SAFETY: as above.
            if unsafe { IsChild(window, focus) }.as_bool() {
                STATE.with(|s| {
                    if let Ok(mut s) = s.try_borrow_mut()
                        && let Some(s) = s.as_mut()
                    {
                        s.last_focus = focus;
                    }
                });
            }
        }
        WM_SETFOCUS => {
            let last = STATE.with(|s| Some(s.try_borrow().ok()?.as_ref()?.last_focus));
            // SAFETY: checked to be one of our controls.
            unsafe {
                if let Some(last) = last
                    && IsChild(window, last).as_bool()
                {
                    let _ = SetFocus(Some(last));
                }
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => paint(window),
        WM_DRAWITEM => {
            // SAFETY: Windows passes a valid structure with this message.
            draw_button(unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) });
            return LRESULT(1);
        }
        WM_CTLCOLOREDIT => {
            let palette = STATE
                .try_with(|s| s.try_borrow().ok()?.as_ref().map(State::palette))
                .ok()
                .flatten()
                .unwrap_or(&LIGHT);
            let dc = HDC(wparam.0 as *mut _);
            // SAFETY: the context is valid while the message is handled.
            unsafe {
                SetTextColor(dc, reference(palette.ink));
                SetBkColor(dc, reference(palette.page));
                SetDCBrushColor(dc, reference(palette.page));
                return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
            }
        }
        // SAFETY: forwards the arguments unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: matched by `EndPaint`.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    let area = paint.rcPaint;
    let drawn = STATE.with_borrow(|state| draw_page(state.as_ref()?, area).ok());
    if let Some(canvas) = drawn {
        copy(&canvas, dc, area.left, area.top);
    }
    // SAFETY: begun above.
    let _ = unsafe { EndPaint(window, &paint) };
}

fn copy(canvas: &Canvas, dc: HDC, x: i32, y: i32) {
    // SAFETY: both contexts are valid for the call.
    let _ = unsafe {
        BitBlt(
            dc,
            x,
            y,
            canvas.width,
            canvas.height,
            Some(canvas.dc()),
            0,
            0,
            SRCCOPY,
        )
    };
}

/// Draws everything except the controls inside `area`.
fn draw_page(state: &State, area: RECT) -> Result<Canvas> {
    let (palette, scale) = (state.palette(), state.scale);
    let mut canvas = Canvas::new(area.right - area.left, area.bottom - area.top)?;
    let all = Rect {
        x: 0.0,
        y: 0.0,
        w: canvas.width as f32,
        h: canvas.height as f32,
    };
    canvas.fill(grown(all, 2.0), 0.0, palette.page, 1.0);
    for widget in &state.widgets {
        let mut r = state.scaled(widget.rect);
        r.x -= area.left as f32;
        r.y -= area.top as f32;
        if r.x > all.w || r.y > all.h || r.x + r.w < 0.0 || r.y + r.h < 0.0 {
            continue;
        }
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
                )?;
            }
            Kind::TextBox { .. } => {
                canvas.outline(r, 8.0 * scale, scale.max(1.0), palette.edge);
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
            Kind::Button { .. } => {}
        }
    }
    Ok(canvas)
}

fn draw_button(item: &DRAWITEMSTRUCT) {
    let canvas = STATE.with_borrow(|state| {
        let state = state.as_ref()?;
        let widget = state.widgets.iter().find(|w| w.id == item.CtlID)?;
        let mut client = RECT::default();
        // SAFETY: the control exists while it asks to be drawn.
        unsafe { GetClientRect(item.hwndItem, &mut client).ok()? };
        let flags = item.itemState;
        let focused = flags.0 & ODS_FOCUS.0 != 0 && flags.0 & ODS_NOFOCUSRECT.0 == 0;
        let pressed = flags.0 & ODS_SELECTED.0 != 0;
        let pointed = state.hovered == item.hwndItem;
        paint_button(
            state,
            widget,
            (client.right, client.bottom),
            focused,
            (pointed, pressed),
        )
        .ok()
    });
    if let Some(canvas) = canvas {
        copy(&canvas, item.hDC, 0, 0);
    }
}

fn paint_button(
    state: &State,
    widget: &Widget,
    size: (i32, i32),
    focused: bool,
    (pointed, pressed): (bool, bool),
) -> Result<Canvas> {
    let (p, scale) = (state.palette(), state.scale);
    let mut canvas = Canvas::new(size.0, size.1)?;
    let all = Rect {
        x: 0.0,
        y: 0.0,
        w: size.0 as f32,
        h: size.1 as f32,
    };
    canvas.fill(grown(all, 2.0), 0.0, state.backdrop(widget.rect), 1.0);
    let Kind::Button { label, look, .. } = &widget.kind else {
        return Ok(canvas);
    };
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
            let (x, y, d) = (all.w - 20.0 * scale, all.h / 2.0, 4.0 * scale);
            let tip = (x, y + d / 2.0);
            canvas.line((x - d, y - d / 2.0), tip, 1.6 * scale, p.ink);
            canvas.line(tip, (x + d, y - d / 2.0), 1.6 * scale, p.ink);
        }
        Look::Switch { on } => {
            let (w, h) = (44.0 * scale, 24.0 * scale);
            let track = Rect {
                x: all.w - w - 4.0 * scale,
                y: (all.h - h) / 2.0,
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
                x: all.w - pad - side_w - 2.0,
                y: (all.h - side_h) / 2.0,
                w: side_w + 2.0,
                h: side_h,
            };
            canvas.text(side, right, small, p.dim)?;
            let w = right.x - 2.0 * pad;
            let title = Rect {
                x: pad,
                y: all.h / 2.0 - 21.0 * scale,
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
            )?;
            let below = Rect {
                x: pad,
                y: all.h / 2.0 + scale,
                w,
                h: 20.0 * scale,
            };
            canvas.text(note, below, small, p.dim)?;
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
        let x = if centered { (all.w - w) / 2.0 } else { pad };
        canvas.text(
            label,
            Rect {
                x,
                y: (all.h - h) / 2.0,
                w,
                h,
            },
            font,
            ink,
        )?;
    }
    if focused {
        let ring = if matches!(look, Look::Primary) {
            p.page
        } else {
            p.ink
        };
        canvas.outline(grown(all, -2.0 * thin), radius - thin, 2.0 * thin, ring);
    }
    Ok(canvas)
}

fn grown(r: Rect, by: f32) -> Rect {
    Rect {
        x: r.x - by,
        y: r.y - by,
        w: r.w + 2.0 * by,
        h: r.h + 2.0 * by,
    }
}

fn to_pixels(r: Rect) -> RECT {
    RECT {
        left: r.x.round() as i32,
        top: r.y.round() as i32,
        right: (r.x + r.w).round() as i32,
        bottom: (r.y + r.h).round() as i32,
    }
}

/// Windows stores colors as blue, green, red.
fn reference(color: Color) -> COLORREF {
    let [b, g, r, _] = color.0.to_le_bytes();
    COLORREF(u32::from_le_bytes([r, g, b, 0]))
}
