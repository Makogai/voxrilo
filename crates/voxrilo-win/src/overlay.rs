use crate::{
    canvas::{Canvas, Color, Font, Rect, measure},
    motion::{self, Place},
    shell::create_window,
    wide,
};
use std::{
    rc::Rc,
    sync::atomic::{AtomicU8, Ordering},
    time::Instant,
};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    },
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{
            DestroyWindow, GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetWindowLongPtrW,
            SetWindowLongPtrW, SetWindowTextW, ULW_ALPHA, UpdateLayeredWindow, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};
use windows::core::{BOOL, PCWSTR, Result, w};

const BARS: usize = 9;
/// Used only while the microphone is open.
const LIVE: Color = Color(0x00FF_5B2E);
/// Design pixels kept free around the shape for its shadow.
pub(crate) const MARGIN: f32 = 24.0;
const EDGE_GAP: f32 = 24.0;
const CARD_WIDTH: f32 = 440.0;
const MAX_BODY_HEIGHT: f32 = 176.0;

pub(crate) struct Theme {
    pub surface: Color,
    pub line: Color,
    pub ink: Color,
    pub dim: Color,
    /// Behind what the mouse points at.
    pub hover: Color,
    pub off: Color,
}

const LIGHT: Theme = Theme {
    surface: Color(0x00FF_FFFF),
    line: Color(0x00DC_DDE0),
    ink: Color(0x0017_181A),
    dim: Color(0x005C_5F67),
    hover: Color(0x00EC_ECEE),
    off: Color(0x009B_9EA5),
};
const DARK: Theme = Theme {
    surface: Color(0x001C_1D20),
    line: Color(0x003A_3C41),
    ink: Color(0x00F4_F4F5),
    dim: Color(0x00A9_ACB3),
    hover: Color(0x0030_3238),
    off: Color(0x006C_6F77),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Listening,
    Writing,
    /// Percent of a model download.
    Downloading(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardButton {
    pub id: u32,
    pub label: String,
}

/// A message that needs an answer. The first button is the main one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub body: String,
    pub buttons: Vec<CardButton>,
}

/// The status pill, on every monitor, and the result card, on one of them.
/// Their windows never take the focus.
pub struct Overlay {
    /// The card, or the pill on the monitor in use.
    window: HWND,
    /// The pill on further monitors.
    others: Vec<HWND>,
    screens: Vec<Screen>,
    /// The monitor in use.
    anchor: HMONITOR,
    at_top: bool,
    content: Option<Content>,
    levels: [f32; BARS / 2 + 1],
    listening_since: Instant,
    frame: usize,
    /// Card buttons in window pixels.
    hits: Vec<(Rect, u32)>,
}

/// The free area of a monitor, and its scale.
#[derive(Clone, Copy)]
struct Screen {
    area: RECT,
    scale: f32,
}

enum Content {
    Pill(Phase),
    Card(Card),
}

impl Overlay {
    pub fn new() -> Result<Self> {
        Ok(Self {
            window: overlay_window()?,
            others: Vec::new(),
            screens: Vec::new(),
            anchor: HMONITOR::default(),
            at_top: false,
            content: None,
            levels: [0.0; BARS / 2 + 1],
            listening_since: Instant::now(),
            frame: 0,
            hits: Vec::new(),
        })
    }

    /// Top or bottom edge of the screen, for what is shown next.
    pub fn set_at_top(&mut self, at_top: bool) {
        self.at_top = at_top;
    }

    /// Chooses the monitor for the cards shown next.
    pub fn anchor_to(&mut self, window: HWND) {
        self.anchor = monitor_in_use(window);
    }

    pub fn show(&mut self, phase: Phase) -> Result<()> {
        if phase == Phase::Listening {
            self.listening_since = Instant::now();
            self.levels = [0.0; BARS / 2 + 1];
        }
        self.present(Content::Pill(phase))
    }

    pub fn show_card(&mut self, card: Card) -> Result<()> {
        self.present(Content::Card(card))
    }

    pub fn is_card(&self) -> bool {
        matches!(self.content, Some(Content::Card(_)))
    }

    pub fn hide(&mut self) {
        self.content = None;
        self.hits.clear();
        motion::hide(self.window);
    }

    /// Feeds the microphone level; the waveform spreads out from its middle.
    pub fn set_level(&mut self, level: f32) -> Result<()> {
        self.levels.rotate_right(1);
        self.levels[0] = level;
        if matches!(self.content, Some(Content::Pill(Phase::Listening))) {
            return self.draw();
        }
        Ok(())
    }

    /// Advances the "Writing" animation.
    pub fn tick(&mut self) -> Result<()> {
        self.frame += 1;
        if matches!(self.content, Some(Content::Pill(Phase::Writing))) {
            return self.draw();
        }
        Ok(())
    }

    /// The card button at a point in window pixels.
    pub fn button_at(&self, x: i32, y: i32) -> Option<u32> {
        let (x, y) = (x as f32, y as f32);
        let hit = self
            .hits
            .iter()
            .find(|(r, _)| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y));
        hit.map(|(_, id)| *id)
    }

    fn present(&mut self, content: Content) -> Result<()> {
        let title = match &content {
            Content::Pill(Phase::Starting) => "Voxrilo: starting".to_owned(),
            Content::Pill(Phase::Listening) => "Voxrilo: listening".to_owned(),
            Content::Pill(Phase::Writing) => "Voxrilo: writing".to_owned(),
            Content::Pill(Phase::Downloading(_)) => "Voxrilo: downloading".to_owned(),
            Content::Card(card) => format!("Voxrilo: {}. {}", card.title, card.body),
        };
        let click_through = matches!(content, Content::Pill(_));
        self.find_screens(click_through)?;
        self.content = Some(content);
        let title = wide(&title);
        // SAFETY: our own window; `title` is NUL-terminated.
        unsafe {
            // Assistive technology reads the title, since the content is drawn.
            let _ = SetWindowTextW(self.window, PCWSTR(title.as_ptr()));
            let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
            let flag = WS_EX_TRANSPARENT.0 as isize;
            let style = if click_through {
                style | flag
            } else {
                style & !flag
            };
            SetWindowLongPtrW(self.window, GWL_EXSTYLE, style);
        }
        self.draw()?;
        motion::show(self.window);
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let theme = theme();
        let mut places = Vec::with_capacity(self.screens.len());
        let mut pictures = Vec::with_capacity(self.screens.len());
        // Most monitors share one scale, and then the picture.
        let mut last: Option<(f32, Rc<Canvas>)> = None;
        let windows = std::iter::once(&self.window).chain(&self.others);
        for (&window, &Screen { area, scale }) in windows.zip(&self.screens) {
            let canvas = match (&self.content, last) {
                (None, _) => return Ok(()),
                (_, Some((same, canvas))) if same == scale => canvas,
                (Some(Content::Pill(phase)), _) => Rc::new(self.draw_pill(*phase, theme, scale)?),
                (Some(Content::Card(card)), _) => {
                    let (canvas, hits) = draw_card(card, theme, scale)?;
                    self.hits = hits;
                    Rc::new(canvas)
                }
            };
            last = Some((scale, Rc::clone(&canvas)));
            let gap = ((EDGE_GAP - MARGIN) * scale) as i32;
            places.push(Place {
                window,
                rest: POINT {
                    x: (area.left + area.right - canvas.width) / 2,
                    y: if self.at_top {
                        area.top + gap
                    } else {
                        area.bottom - canvas.height - gap
                    },
                },
                travel: motion::travel(self.at_top, scale),
            });
            pictures.push(canvas);
        }
        let progress = motion::appear();
        motion::set_places(places.clone());
        for (place, canvas) in places.iter().zip(&pictures) {
            let (position, opacity) = place.at(progress);
            present(place.window, canvas, position, opacity)?;
        }
        Ok(())
    }

    /// Finds the monitors to show something on. The one in use comes first.
    fn find_screens(&mut self, all: bool) -> Result<()> {
        if self.anchor.is_invalid() {
            self.anchor = monitor_in_use(HWND::default());
        }
        let mut found = vec![self.anchor];
        if all {
            found.extend(monitors().into_iter().filter(|m| *m != self.anchor));
        }
        self.screens = found.into_iter().filter_map(screen).collect();
        if self.screens.is_empty() {
            // The monitor in use was unplugged.
            self.anchor = monitor_in_use(HWND::default());
            self.screens.extend(screen(self.anchor));
        }
        while self.others.len() + 1 < self.screens.len() {
            let window = overlay_window()?;
            // Assistive technology and other copies only need the first one.
            // SAFETY: our own window and a constant string.
            let _ = unsafe { SetWindowTextW(window, w!("Voxrilo indicator")) };
            self.others.push(window);
        }
        Ok(())
    }

    fn draw_pill(&self, phase: Phase, theme: &Theme, scale: f32) -> Result<Canvas> {
        const HEIGHT: f32 = 44.0;
        const BARS_WIDTH: f32 = BARS as f32 * 6.0 - 3.0;
        let label = match phase {
            Phase::Starting => "Starting".to_owned(),
            Phase::Listening => {
                let seconds = self.listening_since.elapsed().as_secs();
                format!("{}:{:02}", seconds / 60, seconds % 60)
            }
            Phase::Writing => "Writing".to_owned(),
            Phase::Downloading(percent) => format!("Downloading {percent}%"),
        };
        let font = Font {
            size: 14.0 * scale,
            bold: true,
        };
        // Digits differ in width; measuring zeros keeps the pill from twitching.
        let widest: String = label
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        let (text_w, text_h) = measure(&widest, 400.0 * scale, font);
        let (canvas, shape) = surface(
            14.0 + BARS_WIDTH + 12.0 + text_w / scale + 2.0 + 14.0,
            HEIGHT,
            theme,
            scale,
        )?;
        let mut canvas = canvas;
        let middle = shape.y + shape.h / 2.0;
        for i in 0..BARS {
            let from_middle = i.abs_diff(BARS / 2);
            let (height, color, alpha) = match phase {
                Phase::Starting if from_middle == 0 => (22.0, theme.ink, 1.0),
                Phase::Listening => (3.0 + 19.0 * self.levels[from_middle], LIVE, 1.0),
                Phase::Writing if i == self.frame % BARS => (3.0, theme.ink, 1.0),
                Phase::Downloading(p) if i * 100 < usize::from(p) * BARS => (3.0, theme.ink, 1.0),
                _ => (3.0, theme.ink, 0.3),
            };
            let bar = Rect {
                x: shape.x + (14.0 + i as f32 * 6.0) * scale,
                y: middle - height * scale / 2.0,
                w: 3.0 * scale,
                h: height * scale,
            };
            canvas.fill(bar, 1.5 * scale, color, alpha);
        }
        let text = Rect {
            x: shape.x + (14.0 + BARS_WIDTH + 12.0) * scale,
            y: middle - text_h / 2.0,
            w: text_w + 2.0 * scale,
            h: text_h,
        };
        canvas.text(&label, text, font, theme.ink)?;
        Ok(canvas)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        for window in self.others.iter().chain([&self.window]) {
            // SAFETY: created by this thread and destroyed once.
            let _ = unsafe { DestroyWindow(*window) };
        }
    }
}

fn overlay_window() -> Result<HWND> {
    create_window(
        WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
        WS_POPUP,
    )
}

/// The monitor of a window. The desktop covers all of them, so there the mouse
/// decides, as it does without a window.
fn monitor_in_use(window: HWND) -> HMONITOR {
    // SAFETY: plain queries with valid buffers.
    unsafe {
        let mut class = [0; 16];
        let len = GetClassNameW(window, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        if !["", "Progman", "WorkerW"].contains(&class.as_str()) {
            return MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY);
        }
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        MonitorFromPoint(mouse, MONITOR_DEFAULTTOPRIMARY)
    }
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: the vector below, which outlives the call.
        unsafe { (*(found.0 as *mut Vec<HMONITOR>)).push(monitor) };
        true.into()
    }
    let mut found = Vec::new();
    // SAFETY: the callback only runs during the call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(add),
            LPARAM((&raw mut found).addr() as isize),
        )
    };
    found
}

/// `None` if the monitor is gone.
fn screen(monitor: HMONITOR) -> Option<Screen> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: queries with correctly sized structures.
    unsafe {
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    Some(Screen {
        area: info.rcWork,
        scale: dpi as f32 / 96.0,
    })
}

pub(crate) fn theme() -> &'static Theme {
    if apps_use_light_theme() {
        &LIGHT
    } else {
        &DARK
    }
}

/// Moves a layered window and gives it new content.
pub(crate) fn present(window: HWND, canvas: &Canvas, position: POINT, opacity: u8) -> Result<()> {
    let size = SIZE {
        cx: canvas.width,
        cy: canvas.height,
    };
    let blend = motion::blend(opacity);
    // SAFETY: the canvas outlives the call, which copies its pixels.
    unsafe {
        UpdateLayeredWindow(
            window,
            None,
            Some(&position),
            Some(&size),
            Some(canvas.dc()),
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
}

/// An empty overlay surface with shadow and border. Sizes are in design pixels;
/// the returned shape is in window pixels.
pub(crate) fn surface(
    width: f32,
    height: f32,
    theme: &Theme,
    scale: f32,
) -> Result<(Canvas, Rect)> {
    let size = |v: f32| ((v + 2.0 * MARGIN) * scale).ceil() as i32;
    let mut canvas = Canvas::new(size(width), size(height))?;
    let shape = Rect {
        x: (MARGIN * scale).round(),
        y: (MARGIN * scale).round(),
        w: (width * scale).round(),
        h: (height * scale).round(),
    };
    let radius = 14.0 * scale;
    let shadow = Rect {
        y: shape.y + 4.0 * scale,
        ..shape
    };
    canvas.shadow(shadow, radius, 18.0 * scale, 0.20);
    canvas.fill(shape, radius, theme.surface, 1.0);
    canvas.outline(shape, radius, scale.max(1.0), theme.line);
    Ok((canvas, shape))
}

fn draw_card(card: &Card, theme: &Theme, scale: f32) -> Result<(Canvas, Vec<(Rect, u32)>)> {
    const PADDING: f32 = 16.0;
    const BUTTON_HEIGHT: f32 = 40.0;
    let inner = (CARD_WIDTH - 2.0 * PADDING) * scale;
    let title_font = Font {
        size: 15.0 * scale,
        bold: true,
    };
    let body_font = Font {
        size: 15.0 * scale,
        bold: false,
    };
    let title_h = measure(&card.title, inner, title_font).1;
    let body_h = match card.body.as_str() {
        "" => 0.0,
        body => {
            measure(body, inner, body_font)
                .1
                .min(MAX_BODY_HEIGHT * scale)
                + 8.0 * scale
        }
    };
    let height = 2.0 * PADDING + 14.0 + BUTTON_HEIGHT + (title_h + body_h) / scale;
    let (mut canvas, shape) = surface(CARD_WIDTH, height, theme, scale)?;
    let left = shape.x + PADDING * scale;
    let mut y = shape.y + PADDING * scale;
    canvas.text(
        &card.title,
        Rect {
            x: left,
            y,
            w: inner,
            h: title_h,
        },
        title_font,
        theme.ink,
    )?;
    y += title_h;
    if body_h > 0.0 {
        let gap = 8.0 * scale;
        let rect = Rect {
            x: left,
            y: y + gap,
            w: inner,
            h: body_h - gap,
        };
        canvas.text(&card.body, rect, body_font, theme.dim)?;
        y += body_h;
    }
    y += 14.0 * scale;

    let font = Font {
        size: 14.0 * scale,
        bold: true,
    };
    let mut hits = Vec::with_capacity(card.buttons.len());
    let mut x = left;
    for (i, button) in card.buttons.iter().enumerate() {
        let (text_w, text_h) = measure(&button.label, inner, font);
        let rect = Rect {
            x,
            y,
            w: text_w + 32.0 * scale,
            h: BUTTON_HEIGHT * scale,
        };
        let ink = if i == 0 {
            canvas.fill(rect, 8.0 * scale, theme.ink, 1.0);
            theme.surface
        } else {
            canvas.outline(rect, 8.0 * scale, scale.max(1.0), theme.line);
            theme.ink
        };
        let label = Rect {
            x: rect.x + 16.0 * scale,
            y: rect.y + (rect.h - text_h) / 2.0,
            w: text_w + 2.0,
            h: text_h,
        };
        canvas.text(&button.label, label, font, ink)?;
        hits.push((rect, button.id));
        x += rect.w + 8.0 * scale;
    }
    Ok((canvas, hits))
}

/// 0 follows Windows, 1 is light, 2 is dark.
static FORCED_THEME: AtomicU8 = AtomicU8::new(0);

/// Chooses a light or dark look; `None` follows Windows.
pub fn set_light_theme(light: Option<bool>) {
    let value = light.map_or(0, |light| if light { 1 } else { 2 });
    FORCED_THEME.store(value, Ordering::Relaxed);
}

pub(crate) fn apps_use_light_theme() -> bool {
    match FORCED_THEME.load(Ordering::Relaxed) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    theme_value(w!("AppsUseLightTheme"))
}

/// Follows the taskbar, which has its own light or dark setting.
pub(crate) fn taskbar_is_light() -> bool {
    theme_value(w!("SystemUsesLightTheme"))
}

fn theme_value(name: PCWSTR) -> bool {
    let (mut value, mut size) = (1_u32, size_of::<u32>() as u32);
    // SAFETY: the buffer is a u32, as RRF_RT_REG_DWORD guarantees. If the value
    // is missing, the light default stays.
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    value != 0
}
