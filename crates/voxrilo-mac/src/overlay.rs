use crate::{
    Result,
    canvas::{self, Color, Font, Rect, measure},
    main_thread,
    shell::{UiEvent, every, push_event},
};
use block2::RcBlock;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSAccessibility, NSAnimatablePropertyContainer, NSAnimationContext, NSAppearance,
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSBackingStoreType, NSColor,
    NSEvent, NSPanel, NSPopUpMenuWindowLevel, NSScreen, NSTrackingArea, NSTrackingAreaOptions,
    NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSTimer};
use objc2_quartz_core::{CAMediaTimingFunction, kCAMediaTimingFunctionEaseOut};
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    time::Instant,
};

const BARS: usize = 9;
/// Used only while the microphone is open.
pub(crate) const LIVE: Color = Color(0x00FF_5B2E);
/// Points kept free around the shape for its shadow.
const MARGIN: f32 = 28.0;
const EDGE_GAP: f32 = 24.0;
const CARD_WIDTH: f32 = 440.0;
const MAX_BODY_HEIGHT: f32 = 176.0;
const PILL_HEIGHT: f32 = 44.0;
const BARS_WIDTH: f32 = BARS as f32 * 6.0 - 3.0;
const PADDING: f32 = 16.0;
const BUTTON_HEIGHT: f32 = 40.0;
/// Time and distance of the way in and out.
const SECONDS: f64 = 0.14;
const TRAVEL: f64 = 10.0;

struct Theme {
    surface: Color,
    line: Color,
    ink: Color,
    dim: Color,
    /// Behind what the mouse points at.
    hover: Color,
}

const LIGHT: Theme = Theme {
    surface: Color(0x00FF_FFFF),
    line: Color(0x00DC_DDE0),
    ink: Color(0x0017_181A),
    dim: Color(0x005C_5F67),
    hover: Color(0x00EC_ECEE),
};
const DARK: Theme = Theme {
    surface: Color(0x001C_1D20),
    line: Color(0x003A_3C41),
    ink: Color(0x00F4_F4F5),
    dim: Color(0x00A9_ACB3),
    hover: Color(0x0030_3238),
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

/// What the view draws. Kept while the overlay fades out.
struct Scene {
    content: Option<Content>,
    levels: [f32; BARS / 2 + 1],
    /// Follows `levels` smoothly.
    shown: [f32; BARS / 2 + 1],
    listening_since: Instant,
    frame: usize,
    /// Card buttons, in points of the view.
    hits: Vec<(Rect, u32)>,
    pointed: Option<u32>,
}

impl Scene {
    fn button_at(&self, x: f32, y: f32) -> Option<u32> {
        let hit = self.hits.iter().find(|(r, _)| r.contains(x, y));
        hit.map(|(_, id)| *id)
    }

    /// Moves the bars towards the current level.
    fn ease(&mut self) {
        for (shown, level) in self.shown.iter_mut().zip(self.levels) {
            // Up quickly, down gently.
            let speed = if level > *shown { 0.45 } else { 0.18 };
            *shown += (level - *shown) * speed;
        }
    }

    fn label(&self, phase: Phase) -> String {
        match phase {
            Phase::Starting => "Starting".to_owned(),
            Phase::Listening => {
                let seconds = self.listening_since.elapsed().as_secs();
                format!("{}:{:02}", seconds / 60, seconds % 60)
            }
            Phase::Writing => "Writing".to_owned(),
            Phase::Downloading(percent) => format!("Downloading {percent}%"),
        }
    }

    /// Size of the shape without its margin.
    fn size(&self) -> (f32, f32) {
        match &self.content {
            None => (0.0, 0.0),
            Some(Content::Pill(phase)) => {
                let text = pill_text(&self.label(*phase)).0;
                (14.0 + BARS_WIDTH + 12.0 + text + 16.0, PILL_HEIGHT)
            }
            Some(Content::Card(card)) => {
                let (title, body) = card_text(card);
                let text = title + if body > 0.0 { body + 8.0 } else { 0.0 };
                (CARD_WIDTH, 2.0 * PADDING + 14.0 + BUTTON_HEIGHT + text)
            }
        }
    }

    fn draw(&mut self) {
        let theme = if apps_use_light_theme() {
            &LIGHT
        } else {
            &DARK
        };
        let (w, h) = self.size();
        let shape = Rect {
            x: MARGIN,
            y: MARGIN,
            w,
            h,
        };
        if self.content.is_none() {
            return;
        }
        canvas::raised(shape, 14.0, theme.surface);
        canvas::outline(shape, 14.0, 1.0, theme.line);
        match &self.content {
            Some(Content::Pill(phase)) => self.draw_pill(*phase, shape, theme),
            Some(Content::Card(card)) => {
                self.hits = draw_card(card, shape, theme, self.pointed);
            }
            None => {}
        }
    }

    fn draw_pill(&self, phase: Phase, shape: Rect, theme: &Theme) {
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
                x: shape.x + 14.0 + i as f32 * 6.0,
                y: middle - height / 2.0,
                w: 3.0,
                h: height,
            };
            canvas::fill(bar, 1.5, color, alpha);
        }
        let label = self.label(phase);
        let (w, h) = pill_text(&label);
        let text = Rect {
            x: shape.x + 14.0 + BARS_WIDTH + 12.0,
            y: middle - h / 2.0,
            w: w + 2.0,
            h,
        };
        canvas::text(&label, text, PILL_FONT, theme.ink);
    }
}

const PILL_FONT: Font = Font {
    size: 14.0,
    bold: true,
};
const TITLE_FONT: Font = Font {
    size: 15.0,
    bold: true,
};
const BODY_FONT: Font = Font {
    size: 15.0,
    bold: false,
};

fn pill_text(label: &str) -> (f32, f32) {
    // Digits differ in width; measuring zeros keeps the pill from twitching.
    let widest: String = label
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    measure(&widest, 400.0, PILL_FONT)
}

/// Heights of title and body.
fn card_text(card: &Card) -> (f32, f32) {
    let inner = CARD_WIDTH - 2.0 * PADDING;
    let title = measure(&card.title, inner, TITLE_FONT).1;
    let body = match card.body.as_str() {
        "" => 0.0,
        body => measure(body, inner, BODY_FONT).1.min(MAX_BODY_HEIGHT),
    };
    (title, body)
}

fn draw_card(card: &Card, shape: Rect, theme: &Theme, pointed: Option<u32>) -> Vec<(Rect, u32)> {
    let (title_h, body_h) = card_text(card);
    let mut line = Rect {
        x: shape.x + PADDING,
        y: shape.y + PADDING,
        w: CARD_WIDTH - 2.0 * PADDING,
        h: title_h,
    };
    canvas::text(&card.title, line, TITLE_FONT, theme.ink);
    line.y += title_h;
    if body_h > 0.0 {
        line.y += 8.0;
        line.h = body_h;
        canvas::text(&card.body, line, BODY_FONT, theme.dim);
        line.y += body_h;
    }
    let mut at = Rect {
        y: line.y + 14.0,
        h: BUTTON_HEIGHT,
        ..line
    };
    let mut hits = Vec::with_capacity(card.buttons.len());
    for (i, button) in card.buttons.iter().enumerate() {
        let (text_w, text_h) = measure(&button.label, line.w, PILL_FONT);
        at.w = text_w + 32.0;
        let over = pointed == Some(button.id);
        let ink = if i == 0 {
            canvas::fill(at, 8.0, theme.ink, if over { 0.85 } else { 1.0 });
            theme.surface
        } else {
            if over {
                canvas::fill(at, 8.0, theme.hover, 1.0);
            }
            canvas::outline(at, 8.0, 1.0, theme.line);
            theme.ink
        };
        let label = Rect {
            x: at.x + 16.0,
            y: at.y + (at.h - text_h) / 2.0,
            w: text_w + 2.0,
            h: text_h,
        };
        canvas::text(&button.label, label, PILL_FONT, ink);
        hits.push((at, button.id));
        at.x += at.w + 8.0;
    }
    hits
}

define_class!(
    // SAFETY: the overridden methods keep the contracts of NSView, and there is
    // no `Drop`.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<RefCell<Scene>>]
    struct OverlayView;

    // SAFETY: the signatures match those of NSView and NSResponder.
    impl OverlayView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The first click counts, although our app is never in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.ivars().borrow_mut().draw();
        }

        /// Claims the press, so that the release comes here too.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            push_event(UiEvent::OverlayClick(at.x as i32, at.y as i32));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let pointed = self.ivars().borrow().button_at(at.x as f32, at.y as f32);
            self.point_at(pointed);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.point_at(None);
        }
    }
);

impl OverlayView {
    fn new(mtm: MainThreadMarker, scene: Rc<RefCell<Scene>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(scene);
        // SAFETY: the signature of NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the view handles the events and owns the area.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                <NSTrackingArea as objc2::AllocAnyThread>::alloc(),
                NSRect::ZERO,
                options,
                Some(&this),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn point_at(&self, pointed: Option<u32>) {
        let mut scene = self.ivars().borrow_mut();
        if scene.pointed != pointed {
            scene.pointed = pointed;
            self.setNeedsDisplay(true);
        }
    }
}

/// A window that never takes the focus.
#[derive(Clone)]
struct Sheet {
    panel: Retained<NSPanel>,
    view: Retained<OverlayView>,
}

/// The status pill on every display, and the card on the one in use.
pub struct Overlay {
    /// The first is on the display in use. The others only repeat the pill.
    sheets: Vec<Sheet>,
    scene: Rc<RefCell<Scene>>,
    /// Where the user works; tells the display to appear on.
    anchor: Option<CGPoint>,
    at_top: bool,
    visible: bool,
    /// Counts changes, so that an old fade cannot hide newer content.
    turn: Rc<Cell<u64>>,
    motion: Option<Retained<NSTimer>>,
}

impl Sheet {
    fn new(scene: &Rc<RefCell<Scene>>) -> Self {
        let mtm = main_thread();
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::ZERO,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: we keep the only reference and release it ourselves.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        // Stays when our settings window sends the app to the back.
        panel.setCanHide(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        let view = OverlayView::new(mtm, Rc::clone(scene));
        panel.setContentView(Some(&view));
        Self { panel, view }
    }

    /// Shows the scene at once, or moves it in.
    fn appear(&self, rest: NSRect, moved: Option<f64>) {
        let mut start = rest;
        start.origin.y += moved.unwrap_or_default();
        self.panel
            .setAlphaValue(if moved.is_some() { 0.0 } else { 1.0 });
        self.panel.setFrame_display(start, false);
        self.view.setNeedsDisplay(true);
        self.panel.displayIfNeeded();
        self.panel.orderFrontRegardless();
        if moved.is_some() {
            animate(&self.panel, rest, 1.0, || {});
        }
    }
}

impl Overlay {
    pub fn new() -> Result<Self> {
        let scene = Rc::new(RefCell::new(Scene {
            content: None,
            levels: [0.0; BARS / 2 + 1],
            shown: [0.0; BARS / 2 + 1],
            listening_since: Instant::now(),
            frame: 0,
            hits: Vec::new(),
            pointed: None,
        }));
        Ok(Self {
            sheets: vec![Sheet::new(&scene)],
            scene,
            anchor: None,
            at_top: false,
            visible: false,
            turn: Rc::default(),
            motion: None,
        })
    }

    /// Top or bottom edge of the screen, for what is shown next.
    pub fn set_at_top(&mut self, at_top: bool) {
        self.at_top = at_top;
    }

    /// Chooses the display for what is shown next.
    pub fn anchor_to(&mut self, at: CGPoint) {
        self.anchor = Some(at);
    }

    pub fn show(&mut self, phase: Phase) -> Result<()> {
        if phase == Phase::Listening {
            let mut scene = self.scene.borrow_mut();
            scene.listening_since = Instant::now();
            scene.levels = [0.0; BARS / 2 + 1];
            scene.shown = scene.levels;
        }
        self.present(Content::Pill(phase));
        self.stop_motion();
        if phase == Phase::Listening {
            let (scene, sheets) = (Rc::clone(&self.scene), self.sheets.clone());
            self.motion = Some(every(1.0 / 60.0, move || {
                scene.borrow_mut().ease();
                for sheet in &sheets {
                    sheet.view.setNeedsDisplay(true);
                }
            }));
        }
        Ok(())
    }

    pub fn show_card(&mut self, card: Card) -> Result<()> {
        self.stop_motion();
        self.present(Content::Card(card));
        Ok(())
    }

    pub fn is_card(&self) -> bool {
        self.visible && matches!(self.scene.borrow().content, Some(Content::Card(_)))
    }

    pub fn hide(&mut self) {
        self.stop_motion();
        if !self.visible {
            return;
        }
        self.visible = false;
        self.scene.borrow_mut().hits.clear();
        self.turn.set(self.turn.get() + 1);
        for Sheet { panel, .. } in &self.sheets {
            panel.setIgnoresMouseEvents(true);
            if !motion_wanted() {
                panel.orderOut(None);
                continue;
            }
            let mut frame = panel.frame();
            frame.origin.y += self.travel();
            let (hidden, turn, mine) = (panel.clone(), Rc::clone(&self.turn), self.turn.get());
            animate(panel, frame, 0.0, move || {
                if turn.get() == mine {
                    hidden.orderOut(None);
                }
            });
        }
    }

    /// Feeds the microphone level; the waveform spreads out from its middle.
    pub fn set_level(&mut self, level: f32) -> Result<()> {
        let mut scene = self.scene.borrow_mut();
        scene.levels.rotate_right(1);
        scene.levels[0] = level;
        let size = scene.size();
        drop(scene);
        // The time gets longer after nine minutes.
        let width = f64::from(size.0 + 2.0 * MARGIN);
        if self.visible && width > self.sheets[0].panel.frame().size.width {
            for (sheet, screen) in self.sheets.iter().zip(self.screens()) {
                sheet
                    .panel
                    .setFrame_display(self.place(size, &screen), true);
            }
        }
        Ok(())
    }

    /// Advances the "Writing" animation.
    pub fn tick(&mut self) -> Result<()> {
        self.scene.borrow_mut().frame += 1;
        for sheet in &self.sheets {
            sheet.view.setNeedsDisplay(true);
        }
        Ok(())
    }

    /// The card button at a point of the overlay.
    pub fn button_at(&self, x: i32, y: i32) -> Option<u32> {
        self.scene.borrow().button_at(x as f32, y as f32)
    }

    fn stop_motion(&mut self) {
        if let Some(timer) = self.motion.take() {
            timer.invalidate();
        }
    }

    fn present(&mut self, content: Content) {
        let title = match &content {
            Content::Pill(Phase::Starting) => "Voxrilo: starting".to_owned(),
            Content::Pill(Phase::Listening) => "Voxrilo: listening".to_owned(),
            Content::Pill(Phase::Writing) => "Voxrilo: writing".to_owned(),
            Content::Pill(Phase::Downloading(_)) => "Voxrilo: downloading".to_owned(),
            Content::Card(card) => format!("Voxrilo: {}. {}", card.title, card.body),
        };
        let is_pill = matches!(content, Content::Pill(_));
        let size = {
            let mut scene = self.scene.borrow_mut();
            scene.content = Some(content);
            scene.pointed = None;
            scene.hits.clear();
            scene.size()
        };
        let mut screens = self.screens();
        if !is_pill {
            screens.truncate(1);
        }
        while self.sheets.len() < screens.len() {
            let sheet = Sheet::new(&self.scene);
            // Assistive technology hears of the first one only.
            sheet.panel.setAccessibilityElement(false);
            sheet.panel.setAccessibilityHidden(true);
            self.sheets.push(sheet);
        }
        for unused in self.sheets.iter().skip(screens.len().max(1)) {
            unused.panel.orderOut(None);
        }
        // Assistive technology reads the title, since the content is drawn.
        self.sheets[0].panel.setTitle(&NSString::from_str(&title));
        self.turn.set(self.turn.get() + 1);
        for (sheet, screen) in self.sheets.iter().zip(&screens) {
            sheet.panel.setIgnoresMouseEvents(is_pill);
            // A display may have been connected in the meantime.
            let is_new = !self.visible || !sheet.panel.isVisible();
            let moved = (is_new && motion_wanted()).then(|| self.travel());
            sheet.appear(self.place(size, screen), moved);
        }
        self.visible = true;
    }

    /// From the resting place to where the way in starts and the way out ends.
    fn travel(&self) -> f64 {
        if self.at_top { TRAVEL } else { -TRAVEL }
    }

    /// Where a shape of this size rests, as macOS counts: from the bottom left.
    fn place(&self, size: (f32, f32), screen: &NSScreen) -> NSRect {
        let (w, h) = (
            f64::from(size.0 + 2.0 * MARGIN).ceil(),
            f64::from(size.1 + 2.0 * MARGIN).ceil(),
        );
        let area = screen.visibleFrame();
        let gap = f64::from(EDGE_GAP - MARGIN);
        let x = area.origin.x + (area.size.width - w) / 2.0;
        let y = if self.at_top {
            area.origin.y + area.size.height - h - gap
        } else {
            area.origin.y + gap
        };
        NSRect::new(NSPoint::new(x.round(), y.round()), NSSize::new(w, h))
    }

    /// All displays, starting with the one in use.
    fn screens(&self) -> Vec<Retained<NSScreen>> {
        let mtm = main_thread();
        let mut screens = NSScreen::screens(mtm).to_vec();
        // The first one has the menu bar and the origin of all coordinates.
        let height = screens.first().map_or(0.0, |s| s.frame().size.height);
        let at = self.anchor.unwrap_or(CGPoint::ZERO);
        let holds = |screen: &Retained<NSScreen>| {
            let f = screen.frame();
            let y = height - at.y;
            (f.origin.x..f.origin.x + f.size.width).contains(&at.x)
                && y > f.origin.y
                && y <= f.origin.y + f.size.height
        };
        let used = screens.iter().position(holds).or_else(|| {
            let main = NSScreen::mainScreen(mtm)?;
            screens.iter().position(|screen| *screen == main)
        });
        if let Some(used) = used {
            screens[..=used].rotate_right(1);
        }
        screens
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.stop_motion();
        for sheet in &self.sheets {
            sheet.panel.orderOut(None);
        }
    }
}

fn animate(panel: &Retained<NSPanel>, frame: NSRect, alpha: f64, then: impl Fn() + 'static) {
    let moving = panel.clone();
    let changes = RcBlock::new(move |context: NonNull<NSAnimationContext>| {
        // SAFETY: AppKit passes a valid context.
        let context = unsafe { context.as_ref() };
        context.setDuration(SECONDS);
        // SAFETY: a constant of the framework.
        let curve =
            CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseOut });
        context.setTimingFunction(Some(&curve));
        let panel = moving.animator();
        panel.setAlphaValue(alpha);
        panel.setFrame_display(frame, true);
    });
    let then = RcBlock::new(then);
    NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&then));
}

/// System Settings, Accessibility, Display, Reduce motion.
fn motion_wanted() -> bool {
    !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Chooses a light or dark look; `None` follows macOS. Menus follow too.
pub fn set_light_theme(light: Option<bool>) {
    // SAFETY: constants of AppKit.
    let name = light.map(|light| unsafe {
        if light {
            NSAppearanceNameAqua
        } else {
            NSAppearanceNameDarkAqua
        }
    });
    let appearance = name.and_then(NSAppearance::appearanceNamed);
    NSApplication::sharedApplication(main_thread()).setAppearance(appearance.as_deref());
}

pub(crate) fn apps_use_light_theme() -> bool {
    // SAFETY: constants of AppKit.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let names = NSArray::from_slice(&[light, dark]);
    let app = NSApplication::sharedApplication(main_thread());
    let best = app
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&names);
    best.is_none_or(|name| &*name != dark)
}
