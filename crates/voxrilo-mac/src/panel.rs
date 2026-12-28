//! The settings and setup window.
//!
//! Buttons and text boxes are real AppKit controls, so the keyboard and
//! VoiceOver work as anywhere else. Only their look is drawn here. The app hands
//! over a flat list of widgets; controls keep their identity by id, so an
//! update does not lose the keyboard focus.

use crate::{
    Result,
    canvas::{Color, Font, Rect, fill, lines, measure, outline, text},
    hotkey::key_at,
    main_thread,
    overlay::{LIVE, apps_use_light_theme},
    shell::{UiEvent, delegate, push_event},
    tray::{MenuItem, pop_up},
};
use block2::RcBlock;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityPopUpButtonRole, NSApplication, NSBackingStoreType, NSButton,
    NSEvent, NSEventMask, NSEventModifierFlags, NSFocusRingType, NSResponder, NSScrollView,
    NSTextDelegate, NSTextView, NSTextViewDelegate, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::{Cell, RefCell},
    ptr::{self, NonNull},
    rc::Rc,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// Unique among buttons and text boxes, from 10 up. 0 for the rest.
    pub id: u32,
    /// In points, from the top left of the window.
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

fn palette() -> &'static Palette {
    if apps_use_light_theme() {
        &LIGHT
    } else {
        &DARK
    }
}

/// The content reaches under the title bar, which has no color of its own.
const TITLE_BAR: f32 = 28.0;

/// Moves a widget below the title bar.
fn placed(r: Rect) -> Rect {
    Rect {
        y: r.y + TITLE_BAR,
        ..r
    }
}

define_class!(
    // SAFETY: the overridden methods keep the contracts of NSView, and there is
    // no `Drop`.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Vec<Widget>>]
    struct PageView;

    // SAFETY: the signatures match those of NSView.
    impl PageView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            let palette = palette();
            let size = self.bounds().size;
            let all = Rect {
                x: 0.0,
                y: 0.0,
                w: size.width as f32,
                h: size.height as f32,
            };
            fill(all, 0.0, palette.page, 1.0);
            for widget in self.ivars().borrow().iter() {
                let mut r = placed(widget.rect);
                if widget.rect.y == 0.0 {
                    // The list of pages goes all the way up.
                    r.y = 0.0;
                    r.h += TITLE_BAR;
                }
                let area = r.native();
                let outside = area.origin.x > dirty.origin.x + dirty.size.width
                    || area.origin.y > dirty.origin.y + dirty.size.height
                    || area.origin.x + area.size.width < dirty.origin.x
                    || area.origin.y + area.size.height < dirty.origin.y;
                if !outside {
                    paint(&widget.kind, r, palette);
                }
            }
        }

        /// The Escape key.
        #[unsafe(method(cancelOperation:))]
        fn cancel(&self, _sender: Option<&AnyObject>) {
            push_event(UiEvent::PanelClosed);
        }
    }
);

struct ButtonState {
    kind: RefCell<Kind>,
    backdrop: Cell<Color>,
    pointed: Cell<bool>,
    /// Shared by all buttons: the keyboard was used to move around.
    keyboard: Rc<Cell<bool>>,
}

define_class!(
    // SAFETY: the overridden methods keep the contracts of NSButton, and there
    // is no `Drop`.
    #[unsafe(super = NSButton)]
    #[thread_kind = MainThreadOnly]
    #[ivars = ButtonState]
    struct Button;

    // SAFETY: the signatures match those of NSButton, NSView and NSResponder.
    impl Button {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let state = self.ivars();
            let focused = state.keyboard.get()
                && self
                    .window()
                    .and_then(|w| w.firstResponder())
                    .is_some_and(|r| same(&r, self));
            let size = self.bounds().size;
            paint_button(
                &state.kind.borrow(),
                state.backdrop.get(),
                (size.width as f32, size.height as f32),
                focused,
                (state.pointed.get(), self.isHighlighted()),
            );
        }

        /// Tab reaches every button, also without "Keyboard navigation".
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeKeyView))]
        fn can_become_key_view(&self) -> bool {
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().pointed.set(true);
            self.redraw();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().pointed.set(false);
            self.redraw();
        }
    }
);

fn same(a: &NSResponder, b: &NSResponder) -> bool {
    ptr::eq(a, b)
}

impl Button {
    fn new(mtm: MainThreadMarker, widget: &Widget, keyboard: Rc<Cell<bool>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ButtonState {
            kind: RefCell::new(widget.kind.clone()),
            backdrop: Cell::new(Color(0)),
            pointed: Cell::new(false),
            keyboard,
        });
        // SAFETY: the signature of NSButton's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setBordered(false);
        this.setFocusRingType(NSFocusRingType::None);
        // SAFETY: the delegate has this action and lives as long as the process.
        unsafe {
            this.setTarget(Some(&delegate()));
            this.setAction(Some(sel!(panelClicked:)));
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the button handles the events and owns the area.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&this),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }

    fn redraw(&self) {
        // NSButton has an older method with the same name.
        let view: &NSView = self;
        view.setNeedsDisplay(true);
    }

    fn update(&self, widget: &Widget, backdrop: Color) {
        let state = self.ivars();
        if let Kind::Button { name, look, .. } = &widget.kind {
            self.setTitle(&NSString::from_str(name));
            // Return presses the main button.
            let key = if matches!(look, Look::Primary) {
                "\r"
            } else {
                ""
            };
            self.setKeyEquivalent(&NSString::from_str(key));
            if matches!(look, Look::Choice) {
                // SAFETY: a constant of AppKit.
                self.setAccessibilityRole(Some(unsafe { NSAccessibilityPopUpButtonRole }));
            }
        }
        if *state.kind.borrow() != widget.kind || state.backdrop.get() != backdrop {
            state.kind.replace(widget.kind.clone());
            state.backdrop.set(backdrop);
            self.redraw();
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and there is no `Drop`.
    #[unsafe(super = objc2_foundation::NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<u32>]
    /// Remembers the id of the text box.
    struct Observer;

    // SAFETY: no requirements.
    unsafe impl NSObjectProtocol for Observer {}

    // SAFETY: the signature matches the protocol.
    unsafe impl NSWindowDelegate for Observer {
        /// The app closes the window when it is done with it.
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _window: &NSWindow) -> bool {
            push_event(UiEvent::PanelClosed);
            false
        }
    }

    // SAFETY: the signature matches the protocol.
    unsafe impl NSTextDelegate for Observer {
        #[unsafe(method(textDidEndEditing:))]
        fn ended_editing(&self, _notification: &NSNotification) {
            push_event(UiEvent::PanelEdited(self.ivars().get()));
        }
    }

    // SAFETY: nothing is required.
    unsafe impl NSTextViewDelegate for Observer {}
);

enum Control {
    Button(Retained<Button>),
    Text {
        scroll: Retained<NSScrollView>,
        text: Retained<NSTextView>,
    },
}

impl Control {
    fn view(&self) -> &NSView {
        match self {
            Self::Button(button) => button,
            Self::Text { scroll, .. } => scroll,
        }
    }

    /// What Tab moves to.
    fn key_view(&self) -> &NSView {
        match self {
            Self::Button(button) => button,
            Self::Text { text, .. } => text,
        }
    }
}

pub struct Panel {
    window: Retained<NSWindow>,
    page: Retained<PageView>,
    observer: Retained<Observer>,
    controls: Vec<(u32, Control)>,
    keyboard: Rc<Cell<bool>>,
    reading_keys: Rc<Cell<bool>>,
    monitor: Option<Retained<AnyObject>>,
    shown: bool,
}

impl Panel {
    pub fn new(title: &str) -> Result<Self> {
        let mtm = main_thread();
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::FullSizeContentView;
        // SAFETY: released only by us; see below.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::ZERO,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: we keep a reference of our own.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarAppearsTransparent(true);
        window.setAutorecalculatesKeyViewLoop(false);
        let page = PageView::alloc(mtm).set_ivars(RefCell::default());
        // SAFETY: the signature of NSView's initializer.
        let page: Retained<PageView> =
            unsafe { msg_send![super(page), initWithFrame: NSRect::ZERO] };
        window.setContentView(Some(&page));
        let observer = Observer::alloc(mtm).set_ivars(Cell::new(0));
        // SAFETY: the signature of NSObject's `init`.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        window.setDelegate(Some(ProtocolObject::from_ref(&*observer)));

        let keyboard = Rc::new(Cell::new(false));
        let reading_keys = Rc::new(Cell::new(false));
        let monitor = watch(&window, Rc::clone(&keyboard), Rc::clone(&reading_keys));
        Ok(Self {
            window,
            page,
            observer,
            controls: Vec::new(),
            keyboard,
            reading_keys,
            monitor,
            shown: false,
        })
    }

    /// Replaces the content. `size` is the inner size in points.
    pub fn show(&mut self, size: (f32, f32), widgets: Vec<Widget>) -> Result<()> {
        let size = NSSize::new(size.0.into(), (size.1 + TITLE_BAR).into());
        if self.page.frame().size != size {
            let mut frame = self.window.frame();
            // The top stays where it is.
            frame.origin.y += frame.size.height - size.height;
            frame.origin.x += (frame.size.width - size.width) / 2.0;
            frame.size = size;
            self.window.setFrame_display(frame, false);
        }
        self.window
            .setBackgroundColor(Some(&palette().page.native(1.0)));
        self.update_controls(&widgets);
        let drawn = |w: &&Widget| !matches!(w.kind, Kind::Button { .. });
        let changed = {
            let old = self.page.ivars().borrow();
            !old.iter().filter(drawn).eq(widgets.iter().filter(drawn))
        };
        self.page.ivars().replace(widgets);
        if changed {
            self.page.setNeedsDisplay(true);
        }
        if !self.shown {
            self.shown = true;
            self.window.center();
            self.bring_to_front();
        }
        Ok(())
    }

    pub fn bring_to_front(&self) {
        let app = NSApplication::sharedApplication(main_thread());
        // The user just asked for the window, so it may come to the front.
        #[allow(deprecated, reason = "its successor needs macOS 14")]
        app.activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
    }

    pub fn focus(&self, id: u32) {
        if let Some((_, control)) = self.controls.iter().find(|(i, _)| *i == id) {
            self.window.makeFirstResponder(Some(control.key_view()));
        }
    }

    /// Redraws only the meter.
    pub fn set_levels(&self, new: &[f32]) {
        let mut widgets = self.page.ivars().borrow_mut();
        let area = widgets.iter_mut().find_map(|w| match &mut w.kind {
            Kind::Meter { levels, live } => {
                levels.clear();
                levels.extend_from_slice(new);
                *live = true;
                Some(placed(w.rect))
            }
            _ => None,
        });
        if let Some(area) = area {
            self.page.setNeedsDisplayInRect(area.native());
        }
    }

    /// While on, key presses arrive as `UiEvent::PanelKeys`.
    pub fn read_keys(&self, on: bool) {
        self.reading_keys.set(on);
    }

    /// The content of a text box.
    pub fn text(&self, id: u32) -> Option<String> {
        self.controls.iter().find_map(|(i, control)| match control {
            Control::Text { text, .. } if *i == id => Some(text.string().to_string()),
            _ => None,
        })
    }

    /// Opens a list below a button.
    pub fn open_list(&self, id: u32, items: Vec<MenuItem>) -> Result<()> {
        let widgets = self.page.ivars().borrow();
        if let Some(widget) = widgets.iter().find(|w| w.id == id) {
            let r = placed(widget.rect);
            let at = NSPoint::new(r.x.into(), (r.y + r.h + 4.0).into());
            pop_up(&items, &self.page, at, r.w.into());
        }
        Ok(())
    }

    fn update_controls(&mut self, widgets: &[Widget]) {
        let mtm = main_thread();
        let mut old = std::mem::take(&mut self.controls);
        for widget in widgets {
            let r = placed(widget.rect);
            let known = old
                .iter()
                .position(|(id, _)| *id == widget.id)
                .map(|at| old.remove(at).1);
            let control = match (&widget.kind, known) {
                (Kind::Button { .. }, Some(control @ Control::Button(_)))
                | (Kind::TextBox { .. }, Some(control @ Control::Text { .. })) => control,
                (Kind::Button { .. }, _) => {
                    let button = Button::new(mtm, widget, Rc::clone(&self.keyboard));
                    self.page.addSubview(&button);
                    Control::Button(button)
                }
                (Kind::TextBox { text }, _) => self.new_text_box(widget.id, text, r),
                _ => continue,
            };
            match &control {
                Control::Button(button) => {
                    button.setTag(widget.id as isize);
                    button.setFrame(r.native());
                    button.update(widget, backdrop(widgets, widget.rect));
                    // Colors may have changed too.
                    button.redraw();
                }
                Control::Text { text, .. } => {
                    text.setTextColor(Some(&palette().ink.native(1.0)));
                    text.setInsertionPointColor(Some(&palette().ink.native(1.0)));
                }
            }
            self.controls.push((widget.id, control));
        }
        for (_, control) in old {
            control.view().removeFromSuperview();
        }
        // Tab follows the order of the widgets.
        for (i, (_, control)) in self.controls.iter().enumerate() {
            let next = &self.controls[(i + 1) % self.controls.len()].1;
            // SAFETY: both live as long as the page, which owns them.
            unsafe { control.key_view().setNextKeyView(Some(next.key_view())) };
        }
    }

    fn new_text_box(&self, id: u32, content: &str, r: Rect) -> Control {
        let mtm = main_thread();
        let frame = r.grown(-10.0).native();
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        let inside = NSRect::new(NSPoint::ZERO, frame.size);
        let text = NSTextView::initWithFrame(NSTextView::alloc(mtm), inside);
        text.setDrawsBackground(false);
        text.setRichText(false);
        text.setAllowsUndo(true);
        // What is typed stays as it is.
        text.setAutomaticQuoteSubstitutionEnabled(false);
        text.setAutomaticDashSubstitutionEnabled(false);
        text.setAutomaticTextReplacementEnabled(false);
        text.setAutomaticSpellingCorrectionEnabled(false);
        let font = Font {
            size: 15.0,
            bold: false,
        };
        text.setFont(Some(&font.native()));
        text.setString(&NSString::from_str(content));
        text.setMinSize(NSSize::new(0.0, frame.size.height));
        text.setMaxSize(NSSize::new(frame.size.width, 1e7));
        text.setVerticallyResizable(true);
        self.observer.ivars().set(id);
        text.setDelegate(Some(ProtocolObject::from_ref(&*self.observer)));
        scroll.setDocumentView(Some(&text));
        self.page.addSubview(&scroll);
        Control::Text { scroll, text }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(monitor) = &self.monitor {
            // SAFETY: added by `watch` and removed once.
            unsafe { NSEvent::removeMonitor(monitor) };
        }
        // Else a text box would still report the end of editing.
        self.window.setDelegate(None);
        self.window.close();
        // Gives the focus back to the app the user came from.
        NSApplication::sharedApplication(main_thread()).hide(None);
    }
}

/// Sees key presses and clicks in our window before the controls do.
fn watch(
    window: &Retained<NSWindow>,
    keyboard: Rc<Cell<bool>>,
    reading_keys: Rc<Cell<bool>>,
) -> Option<Retained<AnyObject>> {
    let ours = window.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit passes a valid event.
        let seen = unsafe { event.as_ref() };
        let elsewhere = seen
            .window(main_thread())
            .is_none_or(|w| !ptr::eq(&*w, &*ours));
        if elsewhere {
            return event.as_ptr();
        }
        const TAB: u16 = 48;
        let moves = seen.r#type() == objc2_app_kit::NSEventType::KeyDown;
        if !moves {
            if keyboard.replace(false) {
                redraw_focus(&ours);
            }
            return event.as_ptr();
        }
        if reading_keys.get() {
            let flags = seen.modifierFlags();
            push_event(UiEvent::PanelKeys {
                key: key_at(seen.keyCode()).unwrap_or(0),
                ctrl: flags.contains(NSEventModifierFlags::Control),
                alt: flags.contains(NSEventModifierFlags::Option),
                shift: flags.contains(NSEventModifierFlags::Shift),
                win: flags.contains(NSEventModifierFlags::Command),
            });
            return ptr::null_mut();
        }
        if seen.keyCode() == TAB {
            keyboard.set(true);
            // Also out of a text box, which would insert a tab.
            if seen.modifierFlags().contains(NSEventModifierFlags::Shift) {
                ours.selectPreviousKeyView(None);
            } else {
                ours.selectNextKeyView(None);
            }
            redraw_focus(&ours);
            return ptr::null_mut();
        }
        event.as_ptr()
    });
    let mask = NSEventMask::KeyDown | NSEventMask::LeftMouseDown;
    // SAFETY: the handler returns the event it was given, or nothing.
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) }
}

fn redraw_focus(window: &NSWindow) {
    if let Some(page) = window.contentView() {
        for view in page.subviews() {
            view.setNeedsDisplay(true);
        }
    }
}

/// The color behind a widget.
fn backdrop(widgets: &[Widget], r: Rect) -> Color {
    let shaded = widgets.iter().any(|w| {
        matches!(w.kind, Kind::Surface { .. })
            && w.rect.x <= r.x
            && w.rect.y <= r.y
            && w.rect.x + w.rect.w >= r.x + r.w
            && w.rect.y + w.rect.h >= r.y + r.h
    });
    if shaded {
        palette().side
    } else {
        palette().page
    }
}

/// Draws everything except buttons.
fn paint(kind: &Kind, r: Rect, palette: &Palette) {
    match kind {
        Kind::Surface { radius } => fill(r, *radius, palette.side, 1.0),
        Kind::Line => fill(r, 0.0, palette.line, 1.0),
        Kind::Label {
            text: label,
            size,
            bold,
            ink,
        } => {
            let ink = match ink {
                Ink::Normal => palette.ink,
                Ink::Dim => palette.dim,
                Ink::Warning => palette.warning,
            };
            let font = Font {
                size: *size,
                bold: *bold,
            };
            text(label, r, font, ink);
        }
        Kind::TextBox { .. } => outline(r, 8.0, 1.0, palette.edge),
        Kind::Progress(percent) => {
            fill(r, r.h / 2.0, palette.line, 1.0);
            let w = r.w * f32::from(*percent) / 100.0;
            if w > 0.0 {
                fill(Rect { w, ..r }, r.h / 2.0, palette.ink, 1.0);
            }
        }
        Kind::Meter { levels, live } => {
            let bars = levels.len().max(1) * 2 - 1;
            let step = r.w / bars as f32;
            for i in 0..bars {
                let level = levels.get(i.abs_diff(bars / 2)).copied().unwrap_or(0.0);
                let h = (4.0 + (r.h - 4.0) * level).min(r.h);
                let w = (step * 0.5).max(2.0);
                let bar = Rect {
                    x: r.x + step * i as f32 + (step - w) / 2.0,
                    y: r.y + (r.h - h) / 2.0,
                    w,
                    h,
                };
                fill(bar, w / 2.0, if *live { LIVE } else { palette.edge }, 1.0);
            }
        }
        Kind::Button { .. } => {}
    }
}

fn paint_button(
    kind: &Kind,
    backdrop: Color,
    size: (f32, f32),
    focused: bool,
    (pointed, pressed): (bool, bool),
) {
    let Kind::Button { label, look, .. } = kind else {
        return;
    };
    let p = palette();
    let all = Rect {
        x: 0.0,
        y: 0.0,
        w: size.0,
        h: size.1,
    };
    fill(all, 0.0, backdrop, 1.0);
    const RADIUS: f32 = 8.0;
    let active = if pressed { p.pressed } else { p.selected };
    let pointed = pointed || pressed;
    let surface = if pointed { active } else { p.page };
    let mut ink = p.ink;
    let mut bold = false;
    let mut centered = false;
    const PAD: f32 = 14.0;
    match look {
        Look::Plain => {
            fill(all, RADIUS, surface, 1.0);
            outline(all, RADIUS, 1.0, p.edge);
            centered = true;
        }
        Look::Keys { active } => {
            fill(all, RADIUS, surface, 1.0);
            let (width, color) = if *active { (2.0, p.ink) } else { (1.0, p.edge) };
            outline(all, RADIUS, width, color);
            (centered, bold) = (true, true);
        }
        Look::Primary => {
            let alpha = match (pressed, pointed) {
                (true, _) => 0.7,
                (_, true) => 0.85,
                _ => 1.0,
            };
            fill(all, RADIUS, p.ink, alpha);
            ink = p.page;
            (centered, bold) = (true, true);
        }
        Look::Quiet => {
            if pointed {
                fill(all, RADIUS, active, 1.0);
            }
            centered = true;
        }
        Look::Page { current } => {
            if *current || pointed {
                fill(all, RADIUS, active, 1.0);
            }
            bold = *current;
        }
        Look::Choice => {
            fill(all, RADIUS, surface, 1.0);
            outline(all, RADIUS, 1.0, p.edge);
            let (x, y) = (all.w - 20.0, all.h / 2.0);
            let arrow = [(x - 4.0, y - 2.0), (x, y + 2.0), (x + 4.0, y - 2.0)];
            lines(&arrow, 1.6, p.ink);
        }
        Look::Switch { on } => {
            let (w, h) = (44.0, 24.0);
            let track = Rect {
                x: all.w - w - 4.0,
                y: (all.h - h) / 2.0,
                w,
                h,
            };
            fill(track, h / 2.0, if *on { p.ink } else { p.off }, 1.0);
            let knob = Rect {
                x: if *on {
                    track.x + w - 21.0
                } else {
                    track.x + 3.0
                },
                y: track.y + 3.0,
                w: 18.0,
                h: 18.0,
            };
            fill(knob, 9.0, p.page, 1.0);
        }
        Look::Tile {
            note,
            side,
            selected,
        } => paint_tile(label, note, side, *selected, all, surface, p),
    }
    if !matches!(look, Look::Tile { .. } | Look::Switch { .. }) {
        let font = Font { size: 15.0, bold };
        let room = match look {
            Look::Choice => all.w - PAD - 32.0,
            _ => all.w - 16.0,
        };
        let (w, h) = measure(label, 4000.0, font);
        let w = w.min(room) + 2.0;
        let x = if centered { (all.w - w) / 2.0 } else { PAD };
        let at = Rect {
            x,
            y: (all.h - h) / 2.0,
            w,
            h,
        };
        text(label, at, font, ink);
    }
    if focused {
        let ring = if matches!(look, Look::Primary) {
            p.page
        } else {
            p.ink
        };
        outline(all.grown(-2.0), RADIUS - 1.0, 2.0, ring);
    }
}

fn paint_tile(
    label: &str,
    note: &str,
    side: &str,
    selected: bool,
    all: Rect,
    surface: Color,
    p: &Palette,
) {
    const PAD: f32 = 18.0;
    fill(all, 12.0, surface, 1.0);
    let (width, color) = if selected {
        (2.0, p.ink)
    } else {
        (1.0, p.line)
    };
    outline(all, 12.0, width, color);
    let small = Font {
        size: 14.0,
        bold: false,
    };
    let (side_w, side_h) = measure(side, all.w, small);
    let right = Rect {
        x: all.w - PAD - side_w - 2.0,
        y: (all.h - side_h) / 2.0,
        w: side_w + 2.0,
        h: side_h,
    };
    text(side, right, small, p.dim);
    let title = Rect {
        x: PAD,
        y: all.h / 2.0 - 21.0,
        w: right.x - 2.0 * PAD,
        h: 21.0,
    };
    let bold = Font {
        size: 15.0,
        bold: true,
    };
    text(label, title, bold, p.ink);
    let below = Rect {
        y: all.h / 2.0 + 1.0,
        h: 20.0,
        ..title
    };
    text(note, below, small, p.dim);
}
