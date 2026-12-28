use crate::{
    Error, Result, Window,
    canvas::{Color, Rect, fill},
    hotkey::Shortcut,
    main_thread,
    overlay::LIVE,
    shell::{delegate, later},
};
use block2::RcBlock;
use objc2::{
    AllocAnyThread, MainThreadMarker, MainThreadOnly, Message, rc::Retained, runtime::AnyObject,
    sel,
};
use objc2_app_kit::{
    NSColor, NSControlStateValueOff, NSControlStateValueOn, NSEventMask, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSView,
};
use objc2_foundation::{
    NSDictionary, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use std::cell::RefCell;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    /// `id` must not be 0. A tab in the label separates the shortcut.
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

/// The icon in the menu bar.
pub struct Tray {
    item: Retained<NSStatusItem>,
    recording: bool,
}

impl Tray {
    pub fn new(_window: Window, tooltip: &str) -> Result<Self> {
        let mtm = main_thread();
        // As wide as the icon asks for.
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        let button = item
            .button(mtm)
            .ok_or_else(|| Error::new("the menu bar has no room"))?;
        // SAFETY: the delegate has this action and lives as long as the process.
        unsafe {
            button.setTarget(Some(&delegate()));
            button.setAction(Some(sel!(trayClicked:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
        let mut tray = Self {
            item,
            recording: false,
        };
        tray.set_tip(tooltip)?;
        tray.restore()?;
        Ok(tray)
    }

    /// Draws the icon.
    pub fn restore(&mut self) -> Result<()> {
        if let Some(button) = self.item.button(main_thread()) {
            button.setImage(Some(&icon(self.recording)));
        }
        Ok(())
    }

    pub fn set_recording(&mut self, recording: bool) -> Result<()> {
        if self.recording == recording {
            return Ok(());
        }
        self.recording = recording;
        self.restore()
    }

    pub fn set_tip(&mut self, tooltip: &str) -> Result<()> {
        if let Some(button) = self.item.button(main_thread()) {
            button.setToolTip(Some(&NSString::from_str(tooltip)));
        }
        Ok(())
    }

    /// Opens the menu below the icon.
    pub fn open_menu(&self, items: Vec<MenuItem>) -> Result<()> {
        let mtm = main_thread();
        let menu = build(&items, mtm);
        let item = self.item.clone();
        later(move || {
            // With a menu, a click on the icon opens it in the usual place and
            // keeps the icon highlighted. Returns when the menu is closed.
            OPEN.set(Some(menu.clone()));
            item.setMenu(Some(&menu));
            if let Some(button) = item.button(mtm) {
                // SAFETY: the sender may be nothing.
                unsafe { button.performClick(None) };
            }
            item.setMenu(None);
            OPEN.set(None);
        });
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

/// The mark: a text cursor opened into a waveform.
fn icon(recording: bool) -> Retained<NSImage> {
    let color = if recording { LIVE } else { Color(0) };
    let draw = RcBlock::new(move |_area: NSRect| {
        for (i, height) in [3.0, 8.0, 14.0, 8.0, 3.0].into_iter().enumerate() {
            let bar = Rect {
                x: 2.0 + i as f32 * 3.0,
                y: (18.0 - height) / 2.0,
                w: 2.0,
                h: height,
            };
            fill(bar, 1.0, color, 1.0);
        }
        true.into()
    });
    let image =
        NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(18.0, 18.0), false, &draw);
    // The system colors a template to fit the menu bar.
    image.setTemplate(!recording);
    image
}

thread_local! {
    static OPEN: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
}

/// Gives the open menu new entries.
pub fn update_menu(items: Vec<MenuItem>) {
    if let Some(menu) = OPEN.with_borrow(Clone::clone) {
        menu.removeAllItems();
        add(&menu, &items, main_thread());
    }
}

/// Closes the open menu, if any.
pub fn leave_menu() {
    if let Some(menu) = OPEN.with_borrow(Clone::clone) {
        menu.cancelTrackingWithoutAnimation();
    }
}

/// Menus in the menu bar leave the focus in the user's app.
pub fn return_to_app() {}

/// Opens a menu at a point of a view.
pub(crate) fn pop_up(items: &[MenuItem], view: &NSView, at: NSPoint, width: f64) {
    let menu = build(items, main_thread());
    menu.setMinimumWidth(width);
    let view: Retained<NSView> = view.retain();
    later(move || {
        OPEN.set(Some(menu.clone()));
        menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&view));
        OPEN.set(None);
    });
}

fn build(items: &[MenuItem], mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    add(&menu, items, mtm);
    menu
}

fn add(menu: &NSMenu, items: &[MenuItem], mtm: MainThreadMarker) {
    for item in items {
        match item {
            MenuItem::Separator => menu.addItem(&NSMenuItem::separatorItem(mtm)),
            MenuItem::Command {
                id,
                label,
                checked,
                enabled,
            } => {
                let (title, shortcut) = label.split_once('\t').unwrap_or((label, ""));
                let entry = entry(title, mtm);
                // SAFETY: the delegate has this action and lives as long as the
                // process.
                unsafe {
                    entry.setTarget(Some(&delegate()));
                    entry.setAction(Some(sel!(menuChosen:)));
                }
                entry.setTag(*id as isize);
                entry.setEnabled(*enabled);
                entry.setState(if *checked {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
                if let Some(shortcut) = Shortcut::parse(shortcut) {
                    let (key, modifiers) = shortcut.menu_form();
                    entry.setKeyEquivalent(&NSString::from_str(&key));
                    entry.setKeyEquivalentModifierMask(modifiers);
                }
                menu.addItem(&entry);
            }
            MenuItem::Submenu {
                label,
                value,
                items,
            } => {
                let entry = entry(label, mtm);
                if !value.is_empty() {
                    entry.setAttributedTitle(Some(&with_value(label, value)));
                }
                entry.setSubmenu(Some(&build(items, mtm)));
                menu.addItem(&entry);
            }
        }
    }
}

fn entry(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    // SAFETY: without an action there is nothing to get wrong.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            None,
            &NSString::new(),
        )
    }
}

/// The name of a submenu, followed by its current value in gray.
fn with_value(label: &str, value: &str) -> Retained<NSMutableAttributedString> {
    let value: String = match value.char_indices().nth(28) {
        Some((end, _)) => format!("{}…", value[..end].trim_end()),
        None => value.into(),
    };
    let text = NSString::from_str(&format!("{label}   {value}"));
    let font = NSFont::menuFontOfSize(0.0);
    // SAFETY: a constant of AppKit, with a value of its documented type.
    let title = unsafe {
        let values: [&AnyObject; 1] = [&font];
        let attributes = NSDictionary::from_slices(&[NSFontAttributeName], &values);
        NSMutableAttributedString::initWithString_attributes(
            NSMutableAttributedString::alloc(),
            &text,
            Some(&attributes),
        )
    };
    let start = label.encode_utf16().count();
    let rest = NSRange::new(start, text.length() - start);
    // SAFETY: as above; the range lies within the text.
    unsafe {
        title.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::secondaryLabelColor(),
            rest,
        );
    }
    title
}
