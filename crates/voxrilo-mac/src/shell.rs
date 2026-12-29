//! App setup, event loop and messages from the system.
//!
//! Callbacks only queue events. A run loop source hands them to the application
//! one after the other, also while a menu is open, and never while the
//! application is still busy with an earlier one.

use crate::{Error, Result, main_thread, tray};
use block2::RcBlock;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSControl, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuDelegate, NSMenuItem,
    NSWorkspace, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{
    CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext, kCFRunLoopCommonModes,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSObject, NSObjectProtocol, NSPoint,
    NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, NSURL,
};
use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::c_void,
    fs::File,
    path::Path,
    process::Command,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
    thread,
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    /// Another thread has news.
    Wake,
    Hotkey(i32),
    Timer(usize),
    TrayMenu,
    /// An entry of a menu was chosen.
    MenuChosen(u32),
    /// Never sent here: the menu bar does not forget icons.
    TaskbarCreated,
    /// A click in the overlay, in its own points.
    OverlayClick(i32, i32),
    /// The computer is going to sleep or the screen was locked.
    Suspending,
    SessionEnding,
    /// The user started Voxrilo while it was already running.
    SecondInstance,
    /// A button in the panel was pressed.
    PanelClick(u32),
    /// The focus left a text box in the panel.
    PanelEdited(u32),
    /// A key press while the panel reads a shortcut.
    PanelKeys {
        key: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
    },
    /// Something outside Voxrilo changed that the panel may show.
    PanelRescaled,
    PanelClosed,
}

type Handler = Box<dyn FnMut(UiEvent) -> bool>;

thread_local! {
    static EVENTS: RefCell<VecDeque<UiEvent>> = const { RefCell::new(VecDeque::new()) };
    /// Taken out while it runs.
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    static DELEGATE: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

/// Created once and never freed, so that any thread may use it at any time.
static SOURCE: AtomicPtr<CFRunLoopSource> = AtomicPtr::new(ptr::null_mut());
static WOKEN: AtomicBool = AtomicBool::new(false);

fn poke() {
    // SAFETY: null, or an object that is never freed. Signalling is thread-safe.
    if let Some(source) = unsafe { SOURCE.load(Ordering::Acquire).as_ref() } {
        source.signal();
        if let Some(main) = CFRunLoop::main() {
            main.wake_up();
        }
    }
}

/// For the main thread.
pub(crate) fn push_event(event: UiEvent) {
    EVENTS.with_borrow_mut(|events| events.push_back(event));
    poke();
}

/// Runs `work` soon, outside of any event being handled. Opening a menu blocks
/// until it closes, and events must go on meanwhile.
pub(crate) fn later(work: impl Fn() + 'static) {
    let work = RcBlock::new(work);
    // SAFETY: runs on this thread.
    unsafe { NSRunLoop::mainRunLoop().performBlock(&work) };
    if let Some(main) = CFRunLoop::main() {
        main.wake_up();
    }
}

unsafe extern "C-unwind" fn on_signal(_: *mut c_void) {
    drain();
}

fn drain() {
    if WOKEN.swap(false, Ordering::AcqRel) {
        EVENTS.with_borrow_mut(|events| events.push_back(UiEvent::Wake));
    }
    // Missing if it is running right now, and then it reads the new events too.
    let Some(mut handler) = HANDLER.with_borrow_mut(Option::take) else {
        return;
    };
    while let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
        if !autoreleasepool(|_| handler(event)) {
            drop(handler);
            stop_loop();
            return;
        }
    }
    HANDLER.set(Some(handler));
}

fn stop_loop() {
    let app = NSApplication::sharedApplication(main_thread());
    app.stop(None);
    // The loop looks at the request only after its next event.
    let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::ApplicationDefined,
        NSPoint::ZERO,
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        0,
        0,
    );
    if let Some(event) = event {
        app.postEvent_atStart(&event, true);
    }
}

const OPEN: &str = "app.voxrilo.open";
const QUIT: &str = "app.voxrilo.quit";

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and there is no `Drop`.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    pub(crate) struct Delegate;

    // SAFETY: no requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signatures match the protocol.
    unsafe impl NSApplicationDelegate for Delegate {
        /// The user opened the app again.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _visible: bool) -> bool {
            push_event(UiEvent::SecondInstance);
            false
        }

        /// Perhaps from System Settings, where a permission was given.
        #[unsafe(method(applicationDidBecomeActive:))]
        fn became_active(&self, _notification: &NSNotification) {
            push_event(UiEvent::PanelRescaled);
        }
    }

    // SAFETY: the signatures match the protocol.
    unsafe impl NSMenuDelegate for Delegate {
        /// The menu bar is about to show our menu. It waits for the entries.
        #[unsafe(method(menuNeedsUpdate:))]
        fn needs_update(&self, _menu: &NSMenu) {
            push_event(UiEvent::TrayMenu);
            drain();
        }

        #[unsafe(method(menuDidClose:))]
        fn closed(&self, _menu: &NSMenu) {
            tray::closed();
        }
    }

    // SAFETY: the signatures match how the selectors are used below and by the
    // tray and the panel.
    impl Delegate {
        #[unsafe(method(suspending:))]
        fn suspending(&self, _notification: &NSNotification) {
            push_event(UiEvent::Suspending);
        }

        #[unsafe(method(openRequested:))]
        fn open_requested(&self, _notification: &NSNotification) {
            push_event(UiEvent::SecondInstance);
        }

        #[unsafe(method(quitRequested:))]
        fn quit_requested(&self, _notification: &NSNotification) {
            push_event(UiEvent::SessionEnding);
        }

        #[unsafe(method(permissionsChanged:))]
        fn permissions_changed(&self, _notification: &NSNotification) {
            push_event(UiEvent::PanelRescaled);
        }

        #[unsafe(method(menuChosen:))]
        fn menu_chosen(&self, item: &NSMenuItem) {
            push_event(UiEvent::MenuChosen(item.tag() as u32));
        }

        #[unsafe(method(panelClicked:))]
        fn panel_clicked(&self, control: &NSControl) {
            push_event(UiEvent::PanelClick(control.tag() as u32));
        }

        #[unsafe(method(closePanel:))]
        fn close_panel(&self, _sender: Option<&AnyObject>) {
            push_event(UiEvent::PanelClosed);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            push_event(UiEvent::SessionEnding);
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: the signature of NSObject's `init`.
        unsafe { msg_send![super(this), init] }
    }
}

/// The receiver of clicks from menus and buttons.
pub(crate) fn delegate() -> Retained<Delegate> {
    DELEGATE.with(|d| d.get_or_init(|| Delegate::new(main_thread())).clone())
}

/// Call before creating any window.
pub fn prepare_process() {
    let mtm = main_thread();
    let app = NSApplication::sharedApplication(mtm);
    // Lives in the menu bar, without an icon in the Dock.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate())));
    app.setMainMenu(Some(&main_menu(mtm)));
    observe();
}

/// Never visible, but Cmd+C, Cmd+V and the like work only through a menu.
fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let ours = delegate();
    let entry = |title: &str, action, key: &str, ours: Option<&AnyObject>| {
        // SAFETY: the actions exist on the responders or on our delegate.
        unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            );
            item.setTarget(ours);
            item
        }
    };
    let menu = NSMenu::new(mtm);
    for items in [
        vec![entry("Quit Voxrilo", sel!(quit:), "q", Some(&ours))],
        vec![
            entry("Undo", sel!(undo:), "z", None),
            entry("Redo", sel!(redo:), "Z", None),
            entry("Cut", sel!(cut:), "x", None),
            entry("Copy", sel!(copy:), "c", None),
            entry("Paste", sel!(paste:), "v", None),
            entry("Select All", sel!(selectAll:), "a", None),
            entry("Close", sel!(closePanel:), "w", Some(&ours)),
        ],
    ] {
        let submenu = NSMenu::new(mtm);
        for item in items {
            submenu.addItem(&item);
        }
        let top = NSMenuItem::new(mtm);
        top.setSubmenu(Some(&submenu));
        menu.addItem(&top);
    }
    menu
}

fn observe() {
    let ours = delegate();
    // SAFETY: the selectors exist and take one notification. The delegate lives
    // as long as the process.
    unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserver_selector_name_object(
                &ours,
                sel!(suspending:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
        let center = NSDistributedNotificationCenter::defaultCenter();
        for (selector, name) in [
            (sel!(suspending:), "com.apple.screenIsLocked"),
            (sel!(permissionsChanged:), "com.apple.accessibility.api"),
            (sel!(openRequested:), OPEN),
            (sel!(quitRequested:), QUIT),
        ] {
            let name = NSString::from_str(name);
            center.addObserver_selector_name_object(&ours, selector, Some(&name), None);
        }
    }
}

/// Runs until `handle` returns false.
pub fn run_message_loop(handle: impl FnMut(UiEvent) -> bool) -> Result<()> {
    let handler: Box<dyn FnMut(UiEvent) -> bool + '_> = Box::new(handle);
    // SAFETY: only the lifetime changes. `Cleared` removes the handler before
    // this function returns, however it does.
    let handler: Handler = unsafe { std::mem::transmute(handler) };
    struct Cleared;
    impl Drop for Cleared {
        fn drop(&mut self) {
            HANDLER.set(None);
        }
    }
    let _cleared = Cleared;
    HANDLER.set(Some(handler));
    poke();
    NSApplication::sharedApplication(main_thread()).run();
    Ok(())
}

/// Stands for the app where Windows needs a window.
#[derive(Debug, Clone, Copy)]
pub struct Window(());

/// Receives events and owns the timers.
pub struct HiddenWindow {
    timers: RefCell<HashMap<usize, Retained<NSTimer>>>,
}

impl HiddenWindow {
    pub fn new() -> Result<Self> {
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info: ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(on_signal),
        };
        // SAFETY: the context is copied; `on_signal` runs on the main thread only.
        let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }
            .ok_or_else(|| Error::new("the event loop could not be prepared"))?;
        // SAFETY: a constant of the framework.
        let modes = unsafe { kCFRunLoopCommonModes };
        CFRunLoop::main()
            .ok_or_else(|| Error::new("there is no event loop"))?
            .add_source(Some(&source), modes);
        SOURCE.store(CFRetained::into_raw(source).as_ptr(), Ordering::Release);
        Ok(Self {
            timers: RefCell::default(),
        })
    }

    pub fn handle(&self) -> Window {
        Window(())
    }

    pub fn waker(&self) -> Waker {
        Waker(())
    }

    pub fn start_timer(&self, id: usize, interval_ms: u32) {
        let timer = every(f64::from(interval_ms) / 1000.0, move || {
            push_event(UiEvent::Timer(id));
        });
        if let Some(old) = self.timers.borrow_mut().insert(id, timer) {
            old.invalidate();
        }
    }

    pub fn stop_timer(&self, id: usize) {
        if let Some(timer) = self.timers.borrow_mut().remove(&id) {
            timer.invalidate();
        }
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        for timer in self.timers.borrow().values() {
            timer.invalidate();
        }
    }
}

/// A timer that also runs while a menu is open. Stops when invalidated.
pub(crate) fn every(seconds: f64, work: impl Fn() + 'static) -> Retained<NSTimer> {
    let work = RcBlock::new(move |_: ptr::NonNull<NSTimer>| autoreleasepool(|_| work()));
    // SAFETY: created and run on the main thread.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(seconds, true, &work);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

/// Lets other threads wake the event loop.
#[derive(Clone, Copy)]
pub struct Waker(());

impl Waker {
    pub fn wake(&self) {
        // One wake-up is enough: its handler reads everything pending.
        if !WOKEN.swap(true, Ordering::AcqRel) {
            poke();
        }
    }
}

/// Held for the life of the process, so that only one Voxrilo runs per user.
pub struct SingleInstance(#[allow(dead_code, reason = "closing it releases the lock")] File);

impl SingleInstance {
    /// Returns `None`, after notifying it, if Voxrilo is already running.
    pub fn acquire() -> Result<Option<Self>> {
        let lock = Self::try_lock()?;
        if lock.is_none() {
            tell_running_copy(OPEN);
        }
        Ok(lock)
    }

    fn try_lock() -> Result<Option<Self>> {
        // This folder belongs to the user alone.
        let file = File::create(std::env::temp_dir().join("app.voxrilo.lock"))?;
        Ok(file.try_lock().is_ok().then_some(Self(file)))
    }
}

fn tell_running_copy(what: &str) {
    // SAFETY: a notification without content.
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .postNotificationName_object_userInfo_deliverImmediately(
                &NSString::from_str(what),
                None,
                None,
                true,
            );
    }
}

/// Asks a running copy to quit and waits up to five seconds for it.
pub fn quit_running_copy() -> bool {
    for _ in 0..50 {
        if matches!(SingleInstance::try_lock(), Ok(Some(_))) {
            return true;
        }
        tell_running_copy(QUIT);
        thread::sleep(Duration::from_millis(100));
    }
    false
}

/// For failures before the overlay and tray exist.
pub fn show_fatal_error(message: &str) {
    eprintln!("{message}");
    let alert = NSAlert::new(main_thread());
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str("Voxrilo"));
    alert.setInformativeText(&NSString::from_str(message));
    alert.runModal();
}

/// Opens a folder, a text file or a website in its default app.
pub fn open_with_shell(path: &Path) {
    let text = path.to_string_lossy();
    if text.starts_with("https://") {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(&text)) {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
        return;
    }
    let mut open = Command::new("/usr/bin/open");
    if path.is_file() {
        // Few Macs have an app for .toml files.
        open.arg("-t");
    }
    // `open` ends at once; waiting for it leaves no dead process behind.
    if let Ok(mut child) = open.arg(path).spawn() {
        thread::spawn(move || child.wait());
    }
}
