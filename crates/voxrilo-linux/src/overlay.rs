//! The status pill and the message card.

use crate::{
    canvas::{Canvas, Color, Font, Rect, measure},
    desktop,
    display::{Area, display},
    error::Result,
    popup::Popup,
    shell::{self, UiEvent, push_event},
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};
use x11rb::protocol::{
    Event,
    xproto::{EventMask, Window},
};

const BARS: usize = 9;
/// Used only while the microphone is open.
pub(crate) const LIVE: Color = Color(0x00FF_5B2E);
/// Design pixels kept free around the shape for its shadow.
pub(crate) const MARGIN: f32 = 24.0;
const EDGE_GAP: f32 = 24.0;
const CARD_WIDTH: f32 = 440.0;
const MAX_BODY_HEIGHT: f32 = 176.0;

/// Length of the way in and out, and how far it goes in design pixels.
const MOVE_FOR: f32 = 0.14;
const TRAVEL: f32 = 10.0;
/// The bars cover two thirds of the way to a new level in this time.
const EASE: f32 = 0.045;
pub(crate) const FRAME: Duration = Duration::from_millis(16);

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

enum Content {
    Pill(Phase),
    Card(Card),
}

/// Rising and fading in, or the other way round.
#[derive(Debug, Clone, Copy)]
struct Motion {
    /// 0 is hidden, 1 is in place.
    from: f32,
    showing: bool,
    started: Instant,
}

impl Motion {
    fn progress(&self, now: Instant) -> f32 {
        let time = (now - self.started).as_secs_f32() / MOVE_FOR;
        let left = (1.0 - time.clamp(0.0, 1.0)).powi(3);
        let to = if self.showing { 1.0 } else { 0.0 };
        to + (self.from - to) * left
    }

    fn is_over(&self, now: Instant) -> bool {
        (now - self.started).as_secs_f32() >= MOVE_FOR
    }
}

/// The status pill, on every screen, and the result card, on one of them.
/// Their windows never take the focus.
pub struct Overlay(());

/// The pill on a further screen.
struct Other {
    popup: Popup,
    area: Area,
    rest: (i32, i32),
}

struct State {
    /// The card, or the pill on the screen in use.
    popup: Popup,
    others: Vec<Other>,
    /// Window whose monitor the overlay appears on.
    anchor: Option<Window>,
    at_top: bool,
    content: Option<Content>,
    motion: Motion,
    /// Where it is once it has arrived, and how far away it starts.
    rest: (i32, i32),
    travel: f32,
    /// The newest levels, and what the bars show of them.
    levels: [f32; BARS / 2 + 1],
    shown: [f32; BARS / 2 + 1],
    last_frame: Instant,
    listening_since: Instant,
    frame: usize,
    /// Card buttons in window pixels.
    hits: Vec<(Rect, u32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Does nothing before the overlay exists.
fn with<T: Default>(action: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(|state| state.as_mut().map(action).unwrap_or_default())
}

fn with_result(action: impl FnOnce(&mut State) -> Result<()>) -> Result<()> {
    STATE.with_borrow_mut(|state| state.as_mut().map_or(Ok(()), action))
}

impl Overlay {
    pub fn new() -> Result<Self> {
        let kind = display()?.atoms._NET_WM_WINDOW_TYPE_NOTIFICATION;
        let now = Instant::now();
        STATE.set(Some(State {
            popup: Popup::new(kind, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE)?,
            others: Vec::new(),
            anchor: None,
            at_top: false,
            content: None,
            motion: Motion {
                from: 0.0,
                showing: false,
                started: now,
            },
            rest: (0, 0),
            travel: 0.0,
            levels: [0.0; BARS / 2 + 1],
            shown: [0.0; BARS / 2 + 1],
            last_frame: now,
            listening_since: now,
            frame: 0,
            hits: Vec::new(),
        }));
        Ok(Self(()))
    }

    /// Top or bottom edge of the screen, for what is shown next.
    pub fn set_at_top(&mut self, at_top: bool) {
        with(|state| state.at_top = at_top);
    }

    /// Chooses the monitor for what is shown next.
    pub fn anchor_to(&mut self, window: Window) {
        with(|state| state.anchor = Some(window).filter(|w| *w != x11rb::NONE));
    }

    pub fn show(&mut self, phase: Phase) -> Result<()> {
        with_result(|state| {
            if phase == Phase::Listening {
                state.listening_since = Instant::now();
                state.levels = [0.0; BARS / 2 + 1];
                state.shown = state.levels;
            }
            state.present(Content::Pill(phase))
        })
    }

    pub fn show_card(&mut self, card: Card) -> Result<()> {
        with_result(|state| state.present(Content::Card(card)))
    }

    pub fn is_card(&self) -> bool {
        with(|state| matches!(state.content, Some(Content::Card(_))))
    }

    pub fn hide(&mut self) {
        with(|state| {
            state.content = None;
            state.hits.clear();
            if !state.motion.showing {
                return;
            }
            let now = Instant::now();
            state.motion = Motion {
                from: state.motion.progress(now),
                showing: false,
                started: now,
            };
            let _ = state.popup.set_click_through(true);
            if !desktop::wants_motion() {
                state.hide_windows();
            }
        });
    }

    /// Feeds the microphone level; the waveform spreads out from its middle.
    pub fn set_level(&mut self, level: f32) -> Result<()> {
        with_result(|state| {
            state.levels.rotate_right(1);
            state.levels[0] = level;
            if !desktop::wants_motion() {
                state.shown = state.levels;
            }
            // The clock goes on in silence too.
            if matches!(state.content, Some(Content::Pill(Phase::Listening))) {
                return state.draw();
            }
            Ok(())
        })
    }

    /// Advances the "Writing" animation.
    pub fn tick(&mut self) -> Result<()> {
        with_result(|state| {
            state.frame += 1;
            if matches!(state.content, Some(Content::Pill(Phase::Writing))) {
                return state.draw();
            }
            Ok(())
        })
    }

    /// The card button at a point in window pixels.
    pub fn button_at(&self, x: i32, y: i32) -> Option<u32> {
        let (x, y) = (x as f32, y as f32);
        with(|state| {
            let hit = state
                .hits
                .iter()
                .find(|(r, _)| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y));
            hit.map(|(_, id)| *id)
        })
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        STATE.set(None);
    }
}

impl State {
    fn hide_windows(&mut self) {
        self.popup.hide();
        self.others.clear();
    }

    fn area(&self) -> Result<Area> {
        let display = display()?;
        let anchor = self.anchor.and_then(|w| display.window_area(w));
        Ok(display.free_area(anchor.map(|a| (a.x + a.w / 2, a.y + a.h / 2))))
    }

    /// Gets a window ready for each further screen.
    fn find_others(&mut self) -> Result<()> {
        let display = display()?;
        let mut areas = vec![self.area()?];
        for middle in display.screens() {
            let area = display.free_area(Some(middle));
            if !areas.contains(&area) {
                areas.push(area);
            }
        }
        areas.remove(0);
        self.others.truncate(areas.len());
        for (i, area) in areas.into_iter().enumerate() {
            if let Some(other) = self.others.get_mut(i) {
                other.area = area;
                continue;
            }
            let kind = display.atoms._NET_WM_WINDOW_TYPE_NOTIFICATION;
            let popup = Popup::new(kind, EventMask::NO_EVENT)?;
            popup.set_click_through(true)?;
            self.others.push(Other {
                popup,
                area,
                rest: (0, 0),
            });
        }
        Ok(())
    }

    fn rest(&self, area: Area, canvas: &Canvas, scale: f32) -> (i32, i32) {
        let gap = ((EDGE_GAP - MARGIN) * scale) as i32;
        (
            area.x + (area.w - canvas.width) / 2,
            if self.at_top {
                area.y + gap
            } else {
                area.y + area.h - canvas.height - gap
            },
        )
    }

    fn present(&mut self, content: Content) -> Result<()> {
        let title = match &content {
            Content::Pill(Phase::Starting) => "Voxrilo: starting".to_owned(),
            Content::Pill(Phase::Listening) => "Voxrilo: listening".to_owned(),
            Content::Pill(Phase::Writing) => "Voxrilo: writing".to_owned(),
            Content::Pill(Phase::Downloading(_)) => "Voxrilo: downloading".to_owned(),
            Content::Card(card) => format!("Voxrilo: {}. {}", card.title, card.body),
        };
        let display = display()?;
        display.set_text(self.popup.window, display.atoms._NET_WM_NAME, &title)?;
        self.popup
            .set_click_through(matches!(content, Content::Pill(_)))?;
        if matches!(content, Content::Pill(_)) {
            self.find_others()?;
        } else {
            self.others.clear();
        }
        self.content = Some(content);
        let now = Instant::now();
        if !self.motion.showing {
            self.motion = Motion {
                // Turns around if it was on its way out.
                from: if desktop::wants_motion() {
                    self.motion.progress(now)
                } else {
                    1.0
                },
                showing: true,
                started: now,
            };
        }
        self.draw()
    }

    fn draw(&mut self) -> Result<()> {
        let area = self.area()?;
        let scale = display()?.scale();
        let theme = theme();
        let canvas = match &self.content {
            None => return Ok(()),
            Some(Content::Pill(phase)) => self.draw_pill(*phase, theme, scale),
            Some(Content::Card(card)) => {
                let (canvas, hits) = draw_card(card, theme, scale);
                self.hits = hits;
                canvas
            }
        };
        self.rest = self.rest(area, &canvas, scale);
        self.travel = if self.at_top { -TRAVEL } else { TRAVEL } * scale;
        let now = Instant::now();
        for i in 0..self.others.len() {
            let rest = self.rest(self.others[i].area, &canvas, scale);
            let (at, opacity) = self.place(rest, now);
            let other = &mut self.others[i];
            other.rest = rest;
            other.popup.show(canvas.clone(), at, opacity)?;
        }
        let (at, opacity) = self.place(self.rest, now);
        self.popup.show(canvas, at, opacity)
    }

    fn place(&self, rest: (i32, i32), now: Instant) -> ((i32, i32), f32) {
        let progress = self.motion.progress(now);
        let y = rest.1 + (self.travel * (1.0 - progress)).round() as i32;
        ((rest.0, y), progress)
    }

    fn move_windows(&mut self, now: Instant) -> Result<()> {
        for i in 0..self.others.len() {
            let (at, opacity) = self.place(self.others[i].rest, now);
            self.others[i].popup.move_to(at, opacity)?;
        }
        let (at, opacity) = self.place(self.rest, now);
        self.popup.move_to(at, opacity)
    }

    /// Returns whether it goes on.
    fn step(&mut self, now: Instant) -> Result<bool> {
        if !self.popup.is_visible() {
            return Ok(false);
        }
        let moving = !self.motion.is_over(now);
        if !moving && !self.motion.showing {
            self.hide_windows();
            return Ok(false);
        }
        let passed = (now - self.last_frame).as_secs_f32().min(0.1);
        let mut easing = false;
        if matches!(self.content, Some(Content::Pill(Phase::Listening))) {
            let part = 1.0 - (-passed / EASE).exp();
            for (shown, level) in self.shown.iter_mut().zip(self.levels) {
                let left = level - *shown;
                if left.abs() > 0.01 {
                    *shown += left * part;
                    easing = true;
                }
            }
        }
        self.last_frame = now;
        if easing {
            self.draw()?;
        } else if moving {
            self.move_windows(now)?;
        }
        Ok(moving || easing)
    }

    fn draw_pill(&self, phase: Phase, theme: &Theme, scale: f32) -> Canvas {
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
        let (mut canvas, shape) = surface(
            14.0 + BARS_WIDTH + 12.0 + text_w / scale + 2.0 + 14.0,
            HEIGHT,
            theme,
            scale,
        );
        let middle = shape.y + shape.h / 2.0;
        for i in 0..BARS {
            let from_middle = i.abs_diff(BARS / 2);
            let (height, color, alpha) = match phase {
                Phase::Starting if from_middle == 0 => (22.0, theme.ink, 1.0),
                Phase::Listening => (3.0 + 19.0 * self.shown[from_middle], LIVE, 1.0),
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
        canvas.text(&label, text, font, theme.ink);
        canvas
    }
}

/// Draws the next step of what is moving. Returns when to come back.
pub(crate) fn animate(now: Instant) -> Option<Instant> {
    with(|state| {
        // Arrives exactly in place with the last step.
        let was_moving = !state.motion.is_over(state.last_frame);
        let goes_on = state.step(now).unwrap_or(false);
        if was_moving && !goes_on && state.popup.is_visible() {
            let _ = state.move_windows(now);
        }
        goes_on.then(|| now + FRAME)
    })
}

pub(crate) fn on_event(event: &Event) -> bool {
    with(|state| match event {
        Event::ButtonRelease(e) if e.event == state.popup.window => {
            if e.detail == 1 {
                push_event(UiEvent::OverlayClick(e.event_x.into(), e.event_y.into()));
            }
            true
        }
        Event::Expose(e) if e.window == state.popup.window => {
            if e.count == 0 {
                let (_, opacity) = state.place(state.rest, Instant::now());
                let _ = state.popup.draw(opacity);
            }
            true
        }
        Event::Expose(e) => {
            let other = state.others.iter().find(|o| o.popup.window == e.window);
            if let Some(other) = other
                && e.count == 0
            {
                let (_, opacity) = state.place(other.rest, Instant::now());
                let _ = other.popup.draw(opacity);
            }
            other.is_some()
        }
        _ => false,
    })
}

/// Shows a question by itself and waits for the answer: the number of a button.
pub(crate) fn ask(title: &str, body: &str, buttons: &[&str]) -> Result<usize> {
    let mut overlay = Overlay::new()?;
    let buttons = (0..).zip(buttons).map(|(id, label)| CardButton {
        id,
        label: (*label).into(),
    });
    overlay.show_card(Card {
        title: title.into(),
        body: body.into(),
        buttons: buttons.collect(),
    })?;
    loop {
        while let Some(event) = shell::next_event() {
            if let UiEvent::OverlayClick(x, y) = event
                && let Some(id) = overlay.button_at(x, y)
            {
                return Ok(id as usize);
            }
        }
        shell::turn()?;
    }
}

pub(crate) fn theme() -> &'static Theme {
    if is_light() { &LIGHT } else { &DARK }
}

/// An empty overlay surface with shadow and border. Sizes are in design pixels;
/// the returned shape is in window pixels.
pub(crate) fn surface(width: f32, height: f32, theme: &Theme, scale: f32) -> (Canvas, Rect) {
    let size = |v: f32| ((v + 2.0 * MARGIN) * scale).ceil() as i32;
    let mut canvas = Canvas::new(size(width), size(height));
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
    (canvas, shape)
}

fn draw_card(card: &Card, theme: &Theme, scale: f32) -> (Canvas, Vec<(Rect, u32)>) {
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
    let (mut canvas, shape) = surface(CARD_WIDTH, height, theme, scale);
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
    );
    y += title_h;
    if body_h > 0.0 {
        let gap = 8.0 * scale;
        let rect = Rect {
            x: left,
            y: y + gap,
            w: inner,
            h: body_h - gap,
        };
        canvas.text(&card.body, rect, body_font, theme.dim);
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
        canvas.text(&button.label, label, font, ink);
        hits.push((rect, button.id));
        x += rect.w + 8.0 * scale;
    }
    (canvas, hits)
}

/// 0 follows the desktop, 1 is light, 2 is dark.
static FORCED_THEME: AtomicU8 = AtomicU8::new(0);

/// Chooses a light or dark look; `None` follows the desktop.
pub fn set_light_theme(light: Option<bool>) {
    let value = light.map_or(0, |light| if light { 1 } else { 2 });
    FORCED_THEME.store(value, Ordering::Relaxed);
}

pub(crate) fn is_light() -> bool {
    match FORCED_THEME.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => desktop::prefers_light(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn motion(showing: bool, from: f32) -> Motion {
        Motion {
            from,
            showing,
            started: Instant::now(),
        }
    }

    #[test]
    fn it_arrives_in_place_and_leaves_completely() {
        for showing in [true, false] {
            let motion = motion(showing, 0.5);
            assert_eq!(motion.progress(motion.started), 0.5);
            let end = motion.started + Duration::from_millis(140);
            assert!(motion.is_over(end));
            assert_eq!(motion.progress(end), f32::from(u8::from(showing)));
        }
    }
}
