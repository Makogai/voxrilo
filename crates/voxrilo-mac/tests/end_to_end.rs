//! Runs the packaged app with recorded speech against real text fields in other
//! processes, using the keyboard and mouse like a person.
//!
//! It takes over the desktop for a few minutes, so it only runs on request:
//!
//!     sh scripts/package-macos.sh
//!     cargo test -p voxrilo-mac --test end_to_end -- --ignored
//!
//! VOXRILO_MODEL names the file of the Fast model, SCREENSHOTS a folder for
//! pictures. The terminal needs the Accessibility permission, and for pictures
//! the Screen Recording permission.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--field") => field::run(args.collect()),
        Some("--ignored") => driver::run(),
        _ => println!("end_to_end: takes over the desktop, runs with --ignored only"),
    }
}

/// A small app with real text fields, which keeps their content in a file.
#[cfg(target_os = "macos")]
mod field {
    use block2::RcBlock;
    use objc2::{MainThreadMarker, MainThreadOnly, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSButton, NSEvent,
        NSEventMask, NSEventType, NSMenu, NSMenuItem, NSSecureTextField, NSTextField, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSTimer};
    use std::cell::RefCell;

    pub fn run(args: Vec<String>) {
        let [file, title, x, y] = args.try_into().expect("file, title, x and y");
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let at = NSPoint::new(x.parse().unwrap(), y.parse().unwrap());
        // SAFETY: kept until the process ends.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(at, NSSize::new(super::driver::FIELD_WIDTH, 150.0)),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setTitle(&NSString::from_str(&title));
        let area = |i: f64| {
            NSRect::new(
                NSPoint::new(20.0, 110.0 - 45.0 * i),
                NSSize::new(super::driver::FIELD_WIDTH - 40.0, 24.0),
            )
        };
        let fields = [
            NSTextField::initWithFrame(NSTextField::alloc(mtm), area(0.0)),
            NSTextField::initWithFrame(NSTextField::alloc(mtm), area(1.0)),
            objc2::rc::Retained::into_super(NSSecureTextField::initWithFrame(
                NSSecureTextField::alloc(mtm),
                area(2.0),
            )),
        ];
        let content = window.contentView().unwrap();
        for field in &fields {
            content.addSubview(field);
        }
        let button = NSButton::initWithFrame(
            NSButton::alloc(mtm),
            NSRect::new(NSPoint::new(20.0, 0.0), NSSize::new(80.0, 18.0)),
        );
        content.addSubview(&button);
        window.makeKeyAndOrderFront(None);
        // Cmd+A works only through a menu.
        let (bar, top, edit) = (NSMenu::new(mtm), NSMenuItem::new(mtm), NSMenu::new(mtm));
        // SAFETY: the action exists on the text fields.
        unsafe {
            let all = NSString::from_str("Select All");
            let key = NSString::from_str("a");
            edit.addItemWithTitle_action_keyEquivalent(&all, Some(sel!(selectAll:)), &key);
        }
        top.setSubmenu(Some(&edit));
        bar.addItem(&top);
        app.setMainMenu(Some(&bar));
        let written = RefCell::new(String::from("nothing yet"));
        let watch = RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| {
            // Asking a field directly would end the editing of the text.
            let text = |f: &objc2::rc::Retained<NSTextField>| match f.currentEditor() {
                Some(editor) => editor.string(),
                None => f.stringValue(),
            };
            let now: String = fields.iter().map(|f| format!("{}\n", text(f))).collect();
            if *written.borrow() != now {
                std::fs::write(&file, &now).unwrap();
                written.replace(now);
            }
        });
        let log = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
            // SAFETY: AppKit passes a valid event.
            let e = unsafe { event.as_ref() };
            if e.r#type() == NSEventType::KeyDown {
                let text = e.characters().map(|t| t.to_string());
                eprintln!("field got {text:?}, flags {:#x}", e.modifierFlags().0);
                if e.keyCode() == super::driver::FOCUS_BUTTON {
                    window.makeFirstResponder(Some(&button));
                    return std::ptr::null_mut();
                }
            } else {
                eprintln!("field got flags {:#x}", e.modifierFlags().0);
            }
            event.as_ptr()
        });
        let mask = NSEventMask::KeyDown | NSEventMask::FlagsChanged;
        // SAFETY: the handler returns the event it was given.
        let _log = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &log) };
        // SAFETY: runs on this thread.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.03, true, &watch) };
        app.run();
    }
}

#[cfg(target_os = "macos")]
mod driver {
    use objc2_app_kit::{NSRunningApplication, NSWorkspace};
    use objc2_core_foundation::{
        CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    };
    use objc2_core_graphics::*;
    use objc2_foundation::{NSDistributedNotificationCenter, NSString};
    use std::{
        cell::Cell,
        fs,
        path::{Path, PathBuf},
        process::{Child, Command},
        thread::sleep,
        time::{Duration, Instant},
    };

    pub const FIELD_WIDTH: f64 = 420.0;
    /// Computers without a cache prepare the graphics programs for half a minute.
    const LIMIT: Duration = Duration::from_secs(90);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + LIMIT;
        loop {
            if let Some(value) = ready() {
                return value;
            }
            if Instant::now() > end {
                panic!("waited too long for {what}");
            }
            sleep(ms(5));
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct Window {
        owner: i64,
        id: i64,
        layer: i64,
        area: CGRect,
    }

    /// Windows of a process on the screen, front to back.
    fn windows(process: u32) -> Vec<Window> {
        let all = all_windows().into_iter();
        all.filter(|w| w.owner == i64::from(process)).collect()
    }

    /// Our icon in the menu bar, which is the newest and so the leftmost. Its
    /// window belongs to the system since macOS 26.
    fn icon() -> CGRect {
        let icons = all_windows().into_iter().filter(|w| w.layer == STATUS);
        let areas = icons.map(|w| w.area).filter(|a| a.size.width < 60.0);
        areas
            .min_by(|a, b| a.origin.x.total_cmp(&b.origin.x))
            .expect("no icon in the menu bar")
    }

    fn all_windows() -> Vec<Window> {
        let options = CGWindowListOption::OptionOnScreenOnly;
        let list = CGWindowListCopyWindowInfo(options, 0).expect("needs a desktop session");
        // SAFETY: the documented content is dictionaries with string keys.
        let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
            unsafe { CFRetained::cast_unchecked(list) };
        // SAFETY: constants of the framework.
        let (owner, layer, id, bounds) = unsafe {
            (
                kCGWindowOwnerPID,
                kCGWindowLayer,
                kCGWindowNumber,
                kCGWindowBounds,
            )
        };
        list.iter()
            .filter_map(|w| {
                let number = |key: &CFString| w.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
                let bounds = w.get(bounds)?.downcast::<CFDictionary>().ok()?;
                let mut area = CGRect::ZERO;
                // SAFETY: a dictionary in the documented form, and a valid pointer.
                unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut area) };
                Some(Window {
                    owner: number(owner)?,
                    id: number(id)?,
                    layer: number(layer)?,
                    area,
                })
            })
            .collect()
    }

    const CONTROL: (u16, CGEventFlags) = (59, CGEventFlags::MaskControl);
    const OPTION: (u16, CGEventFlags) = (58, CGEventFlags::MaskAlternate);
    const COMMAND: (u16, CGEventFlags) = (55, CGEventFlags::MaskCommand);
    const KEY_A: u16 = 0;
    const KEY_C: u16 = 8;
    const KEY_D: u16 = 2;
    /// F5 moves the focus of the test app to its button.
    pub const FOCUS_BUTTON: u16 = 96;
    const BACKSPACE: u16 = 51;
    const TAB: u16 = 48;
    const ESCAPE: u16 = 53;
    const DOWN: u16 = 125;
    const RIGHT: u16 = 124;

    fn key(code: u16, down: bool, flags: CGEventFlags) {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
        let event = CGEvent::new_keyboard_event(source.as_deref(), code, down).unwrap();
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        sleep(ms(8));
    }

    fn press(modifiers: &[(u16, CGEventFlags)], code: u16) {
        press_during(modifiers, code, || sleep(ms(40)));
    }

    fn press_during(modifiers: &[(u16, CGEventFlags)], code: u16, work: impl FnOnce()) {
        let mut flags = CGEventFlags::empty();
        for (key_code, flag) in modifiers {
            flags |= *flag;
            key(*key_code, true, flags);
        }
        key(code, true, flags);
        work();
        key(code, false, flags);
        for (key_code, flag) in modifiers.iter().rev() {
            flags.remove(*flag);
            key(*key_code, false, flags);
        }
    }

    fn mouse(kind: CGEventType, x: f64, y: f64) {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
        let at = CGPoint { x, y };
        let event = CGEvent::new_mouse_event(source.as_deref(), kind, at, CGMouseButton::Left);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
        sleep(ms(15));
    }

    fn click(x: f64, y: f64) {
        mouse(CGEventType::MouseMoved, x, y);
        mouse(CGEventType::LeftMouseDown, x, y);
        mouse(CGEventType::LeftMouseUp, x, y);
    }

    /// Takes a picture of the screen or of one window, if pictures are wanted.
    fn picture(name: &str, window: Option<i64>) {
        let Some(folder) = std::env::var_os("SCREENSHOTS").map(PathBuf::from) else {
            return;
        };
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new("/usr/sbin/screencapture");
        command.arg("-x");
        if let Some(id) = window {
            command.arg("-o").arg(format!("-l{id}"));
        }
        command.arg(folder.join(format!("{name}.png")));
        assert!(command.status().unwrap().success(), "no picture of {name}");
    }

    fn output(program: &str, args: &[&str]) -> String {
        let output = Command::new(program).args(args).output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    struct Fields {
        process: Child,
        file: PathBuf,
    }

    impl Fields {
        fn open(folder: &Path, title: &str, x: f64, y: f64) -> Self {
            let file = folder.join(format!("{title}.txt"));
            let process = Command::new(std::env::current_exe().unwrap())
                .arg("--field")
                .args([
                    &file.to_string_lossy(),
                    title,
                    &x.to_string(),
                    &y.to_string(),
                ])
                .spawn()
                .unwrap();
            let fields = Self { process, file };
            until("the test fields", || fields.file.exists().then_some(()));
            until("their window", || fields.window());
            fields
        }

        fn window(&self) -> Option<Window> {
            windows(self.process.id())
                .into_iter()
                .find(|w| w.layer == 0)
        }

        /// Clicks into field 0, 1 or 2 (the password field).
        fn focus(&self, index: usize) {
            let area = self.window().unwrap().area;
            let bottom = area.origin.y + area.size.height;
            let y = bottom - (110.0 - 45.0 * index as f64) - 12.0;
            click(area.origin.x + FIELD_WIDTH - 60.0, y);
            sleep(ms(400));
        }

        fn clear(&self, index: usize) {
            self.focus(index);
            press(&[COMMAND], KEY_A);
            press(&[], BACKSPACE);
            sleep(ms(150));
        }

        fn text(&self, index: usize) -> String {
            let all = fs::read_to_string(&self.file).unwrap();
            all.lines().nth(index).unwrap_or_default().to_owned()
        }
    }

    impl Drop for Fields {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    /// In the settings of a test: starts without a speech model.
    const NEW_USER: &str = "# new user";
    const MODEL: &str = "models/ggml-base-q5_1.bin";

    struct Voxrilo {
        started: Child,
        /// Differs from `started` if macOS started it.
        process: u32,
        folder: PathBuf,
    }

    impl Voxrilo {
        fn start(name: &str, more: &str) -> Self {
            Self::launch(name, more, false)
        }

        /// `by_itself` starts it as Finder does. Otherwise it is part of the
        /// terminal, and has the permissions of the terminal.
        fn launch(name: &str, more: &str, by_itself: bool) -> Self {
            let folder =
                std::env::temp_dir().join(format!("voxrilo-e2e-{}-{name}", std::process::id()));
            fs::create_dir_all(folder.join("models")).unwrap();
            let model = std::env::var_os("VOXRILO_MODEL").expect("VOXRILO_MODEL is not set");
            if !more.contains(NEW_USER) {
                fs::copy(model, folder.join(MODEL)).unwrap();
            }
            let config = "model = \"fast\"\nlanguage = \"en\"\ntrailing_space = false\n";
            fs::write(folder.join("config.toml"), format!("{config}{more}")).unwrap();
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let root = root.canonicalize().unwrap();
            let bundle = root.join("dist/Voxrilo.app");
            assert!(bundle.exists(), "run scripts/package-macos.sh first");
            let program = bundle.join("Contents/MacOS/voxrilo");
            let mut command = if by_itself {
                let mut open = Command::new("/usr/bin/open");
                open.arg("-n").arg(&bundle).arg("--args");
                open
            } else {
                Command::new(&program)
            };
            command
                .arg("--data-dir")
                .arg(&folder)
                .arg("--fixture")
                .arg(root.join("third_party/whisper.cpp/samples/jfk.wav"))
                .arg("--trace")
                .arg(folder.join("trace.txt"));
            let child = command.spawn().unwrap();
            let mut app = Self {
                process: child.id(),
                started: child,
                folder,
            };
            app.wait_for("ready", 1);
            if by_itself {
                let wanted = app.folder.to_string_lossy().into_owned();
                let found = output("/usr/bin/pgrep", &["-f", &wanted]);
                app.process = found.lines().next().unwrap().parse().unwrap();
            }
            sleep(ms(500));
            app
        }

        /// Step names with their times in microseconds.
        fn steps(&self) -> Vec<(u64, String)> {
            let trace = fs::read_to_string(self.folder.join("trace.txt")).unwrap_or_default();
            trace
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .map(|(at, name)| (at.parse().unwrap(), name.to_owned()))
                .collect()
        }

        fn count(&self, step: &str) -> usize {
            self.steps().iter().filter(|(_, name)| name == step).count()
        }

        fn wait_for(&self, step: &str, times: usize) {
            let end = Instant::now() + LIMIT;
            while self.count(step) < times {
                let steps = self.steps();
                let last = &steps[steps.len().saturating_sub(12)..];
                assert!(
                    Instant::now() < end,
                    "waited too long for `{step}`, time {times}, after {last:?}"
                );
                sleep(ms(5));
            }
        }

        fn shortcut(&self) {
            press(&[CONTROL, OPTION], KEY_D);
        }

        /// Dictates for a while and stops.
        fn dictate(&self, time: Duration) {
            let before = self.count("listening");
            self.shortcut();
            self.wait_for("listening", before + 1);
            sleep(time);
            self.shortcut();
        }

        fn window(&self, layer: i64) -> Option<Window> {
            windows(self.process).into_iter().find(|w| w.layer == layer)
        }

        fn open_settings(&self) -> Window {
            let name = NSString::from_str("app.voxrilo.open");
            // SAFETY: a notification without content, as a second copy sends it.
            unsafe {
                NSDistributedNotificationCenter::defaultCenter()
                    .postNotificationName_object_userInfo_deliverImmediately(
                        &name, None, None, true,
                    );
            }
            let window = until("the settings", || self.window(0));
            sleep(ms(600));
            window
        }

        /// Milliseconds from the click on the icon until the menu is there.
        fn open_menu(&self) -> f64 {
            let icon = icon();
            let x = icon.origin.x + icon.size.width / 2.0;
            let y = icon.origin.y + icon.size.height / 2.0;
            mouse(CGEventType::MouseMoved, x, y);
            let clicked = Instant::now();
            mouse(CGEventType::LeftMouseDown, x, y);
            until("the menu", || self.window(POP_UP));
            let took = clicked.elapsed().as_secs_f64() * 1000.0;
            mouse(CGEventType::LeftMouseUp, x, y);
            sleep(ms(400));
            took
        }
    }

    const STATUS: i64 = 25;
    const POP_UP: i64 = 101;

    impl Drop for Voxrilo {
        fn drop(&mut self) {
            let id = self.process.to_string();
            let _ = Command::new("/bin/kill").args(["-9", &id]).status();
            let _ = self.started.wait();
            sleep(ms(300));
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    thread_local! {
        static PASSED: Cell<usize> = const { Cell::new(0) };
        static FAILED: Cell<usize> = const { Cell::new(0) };
    }

    fn passed(what: &str) {
        println!("ok: {what}");
        PASSED.set(PASSED.get() + 1);
    }

    /// Runs one part. The others go on if it fails.
    fn part(name: &str, work: impl FnOnce()) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            println!("FAILED: {name}");
            picture(&format!("failed-{name}"), None);
            let front = NSWorkspace::sharedWorkspace().frontmostApplication();
            println!("in front: {:?}", front.and_then(|a| a.bundleIdentifier()));
            for window in all_windows().iter().filter(|w| w.layer == 0) {
                let owner = window.owner as i32;
                let app = NSRunningApplication::runningApplicationWithProcessIdentifier(owner);
                let app = app.and_then(|a| a.bundleIdentifier());
                println!("window {} of {app:?}, process {owner}", window.id);
            }
            FAILED.set(FAILED.get() + 1);
            // Whatever is open.
            press(&[], ESCAPE);
            press(&[], ESCAPE);
            sleep(ms(500));
        }
    }

    fn times(text: &str) -> usize {
        text.to_lowercase().matches("my fellow americans").count()
    }

    pub fn run() {
        let folder = std::env::temp_dir().join(format!("voxrilo-fields-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let ours = Fields::open(&folder, "first", 40.0, 420.0);
        let other = Fields::open(&folder, "second", 520.0, 420.0);
        for look in ["light", "dark"] {
            let config = format!("sounds = false\ntheme = \"{look}\"\n");
            let start = || Voxrilo::start(look, &config);
            part("menu", || menu(&start(), look));
            part("password", || password(&start(), &ours, look));
            if look == "light" {
                part("dictation", || dictation(&start(), &ours));
                part("late-release", || late_release(&start(), &ours));
                part("focus", || focus(&start(), &ours, &other));
                part("screens", || screens(&ours));
                part("no-text-field", || no_text_field(&ours));
                part("escape", || escape(&start(), &ours));
                part("menu-shortcut", || shortcut_in_menu(&start(), &ours));
            }
            part("permission", || permission(&ours, look));
            part("settings", || settings(&start(), look));
            part("setup", || setup(&start(), look));
        }
        part("new-user", new_user);
        part("textedit", || {
            text_edit(&Voxrilo::start("textedit", "sounds = false\n"), &folder);
        });
        part("processor", || {
            let app = Voxrilo::start("processor", "sounds = false\ngraphics_card = false\n");
            ours.clear(0);
            for round in 1..=3 {
                app.dictate(ms(4000));
                app.wait_for("inserted", round);
            }
            println!("on the processor:");
            report(&app.steps());
            passed("recognition without the graphics chip");
        });
        part("idle", || {
            ours.focus(0);
            idle();
        });
        fs::remove_dir_all(&folder).unwrap();
        println!(
            "{} checks passed, {} parts failed",
            PASSED.get(),
            FAILED.get()
        );
        assert_eq!(FAILED.get(), 0);
    }

    fn dictation(app: &Voxrilo, ours: &Fields) {
        ours.clear(0);
        let mut found = Vec::new();
        for round in 1..=4 {
            if round == 4 {
                // One press: the pause after the speech ends the dictation.
                app.shortcut();
            } else {
                app.dictate(ms(4000));
            }
            app.wait_for("inserted", round);
            sleep(ms(400));
            println!("round {round}: {}", ours.text(0));
            found.push(times(&ours.text(0)));
            if round > 1 {
                // The next one replaces everything selected.
                press(&[COMMAND], KEY_A);
            }
        }
        report(&app.steps());
        assert_eq!(found, [1, 2, 1, 1]);
        passed("text arrives exactly once and replaces the selection");
    }

    /// The pill shows on every display, the card only on the one in use.
    fn screens(ours: &Fields) {
        let displays = displays();
        let on = |app: &Voxrilo, display: &CGRect| {
            let shown = windows(app.process).into_iter().filter(|w| {
                let middle = w.area.origin.x + w.area.size.width / 2.0;
                let left = display.origin.x;
                w.layer == POP_UP && (left..left + display.size.width).contains(&middle)
            });
            shown.count()
        };
        let app = Voxrilo::start("screens", "sounds = false\n");
        ours.focus(0);
        press(&[], FOCUS_BUTTON);
        app.shortcut();
        app.wait_for("listening", 1);
        sleep(ms(4000));
        let pills: Vec<_> = displays.iter().map(|d| on(&app, d)).collect();
        app.shortcut();
        app.wait_for("not-inserted", 1);
        sleep(ms(600));
        let cards: Vec<_> = displays.iter().map(|d| on(&app, d)).collect();
        println!(
            "displays: {}, pills {pills:?}, cards {cards:?}",
            displays.len()
        );
        assert!(pills.iter().all(|&count| count == 1));
        // The test windows are on the main display, which comes first.
        assert_eq!((cards[0], cards.iter().sum::<usize>()), (1, 1));
        passed("the pill is on every display, the card on the one in use");
    }

    fn displays() -> Vec<CGRect> {
        let (mut ids, mut count) = ([0; 8], 0);
        // SAFETY: the buffer has the length given.
        unsafe { CGGetActiveDisplayList(8, ids.as_mut_ptr(), &mut count) };
        ids[..count as usize]
            .iter()
            .map(|&id| CGDisplayBounds(id))
            .collect()
    }

    /// A busy computer notices the release of the shortcut late. The tap must
    /// not count as holding it, which would end the recording.
    fn late_release(app: &Voxrilo, ours: &Fields) {
        let signal = |name: &str| {
            let id = app.process.to_string();
            let sent = Command::new("/bin/kill").args([name, &id]).status();
            assert!(sent.unwrap().success());
        };
        ours.clear(0);
        press_during(&[CONTROL, OPTION], KEY_D, || {
            sleep(ms(100));
            signal("-STOP");
        });
        sleep(ms(700));
        signal("-CONT");
        app.wait_for("listening", 1);
        sleep(ms(4000));
        assert_eq!(app.count("recorded"), 0, "the recording ended by itself");
        app.shortcut();
        app.wait_for("inserted", 1);
        sleep(ms(400));
        assert_eq!(times(&ours.text(0)), 1);
        passed("a tap stays a tap while the computer is busy");
    }

    /// A real app, with formatted text.
    fn text_edit(app: &Voxrilo, folder: &Path) {
        let file = folder.join("note.txt");
        fs::write(&file, "Before. ").unwrap();
        let open = Command::new("/usr/bin/open")
            .args(["-a", "TextEdit"])
            .arg(&file)
            .status();
        assert!(open.unwrap().success());
        let window = until("TextEdit", || {
            let id = output("/usr/bin/pgrep", &["-x", "TextEdit"]).parse().ok()?;
            windows(id).into_iter().find(|w| w.layer == 0)
        });
        sleep(ms(1500));
        let area = window.area;
        click(area.origin.x + 200.0, area.origin.y + 200.0);
        sleep(ms(500));
        press(&[COMMAND], DOWN);
        app.dictate(ms(4000));
        app.wait_for("inserted", 1);
        sleep(ms(600));
        picture("textedit", None);
        press(&[COMMAND], KEY_A);
        press(&[COMMAND], KEY_C);
        sleep(ms(400));
        let text = output("/usr/bin/pbpaste", &[]);
        let _ = Command::new("/usr/bin/pkill")
            .args(["-x", "TextEdit"])
            .status();
        sleep(ms(500));
        println!("TextEdit: {text}");
        assert!(
            text.starts_with("Before. And") && times(&text) == 1,
            "{text}"
        );
        println!("a later start of the program:");
        report(&app.steps());
        passed("dictation into TextEdit");
    }

    fn focus(app: &Voxrilo, ours: &Fields, other: &Fields) {
        other.clear(0);
        ours.clear(1);
        ours.clear(0);
        app.dictate(ms(4000));
        other.focus(0);
        app.wait_for("not-inserted", 1);
        sleep(ms(600));
        picture("card-text-light", None);
        assert_eq!(
            (ours.text(0), other.text(0)),
            (String::new(), String::new())
        );
        passed("another app in front: nothing is typed");

        // The card is ours, but the focus stays in the other app.
        let card = app.window(POP_UP).expect("no card").area;
        let buttons = card.origin.y + card.size.height - 28.0 - 16.0 - 20.0;
        click(card.origin.x + 28.0 + 16.0 + 40.0, buttons);
        app.wait_for("inserted", 1);
        sleep(ms(400));
        assert_eq!((times(&other.text(0)), ours.text(0)), (1, String::new()));
        passed("Insert here types into the field with the focus");

        ours.focus(0);
        app.dictate(ms(4000));
        ours.focus(1);
        app.wait_for("not-inserted", 2);
        sleep(ms(400));
        assert_eq!((ours.text(0), ours.text(1)), (String::new(), String::new()));
        passed("another field in the same window: nothing is typed");

        ours.focus(0);
        app.dictate(ms(4000));
        ours.focus(2);
        app.wait_for("not-inserted", 3);
        sleep(ms(400));
        assert_eq!((ours.text(0), ours.text(2)), (String::new(), String::new()));
        assert_eq!(app.count("inserted"), 1);
        passed("a password field after the recording: nothing is typed");
    }

    /// The words must not vanish if there is nothing to type them into.
    fn no_text_field(ours: &Fields) {
        let nowhere = |app: &Voxrilo, place: &str| {
            ours.clear(1);
            ours.clear(0);
            if place == "button" {
                press(&[], FOCUS_BUTTON);
            } else {
                // The desktop, away from the windows and icons.
                click(480.0, 480.0);
            }
            sleep(ms(1000));
            app.dictate(ms(4000));
        };
        for place in ["button", "desktop"] {
            let app = Voxrilo::start(place, "sounds = false\n");
            nowhere(&app, place);
            app.wait_for("not-inserted", 1);
            sleep(ms(600));
            picture(&format!("card-no-field-{place}"), None);
            assert!(app.window(POP_UP).is_some(), "no card");
            assert_eq!((ours.text(0), app.count("inserted")), (String::new(), 0));
            passed(&format!("the words stay on a card: {place}"));
            if place == "desktop" {
                // The first click moved all windows aside.
                click(480.0, 480.0);
                sleep(ms(1000));
            }
        }

        let app = Voxrilo::start("held", "sounds = false\ntyping = \"as-i-speak\"\n");
        ours.clear(0);
        press(&[], FOCUS_BUTTON);
        sleep(ms(500));
        app.shortcut();
        app.wait_for("listening", 1);
        sleep(ms(9000));
        assert_eq!((ours.text(0), app.count("typed")), (String::new(), 0));
        ours.focus(0);
        // The recording ends by itself, with the pause after the speech.
        app.wait_for("recognized", 1);
        sleep(ms(1500));
        println!("held words: {}", ours.text(0));
        assert_eq!(times(&ours.text(0)), 1);
        passed("words spoken without a text field are typed once there is one");
    }

    fn escape(app: &Voxrilo, ours: &Fields) {
        ours.clear(0);
        app.shortcut();
        app.wait_for("listening", 1);
        sleep(ms(800));
        press(&[], ESCAPE);
        sleep(ms(1000));
        assert_eq!((ours.text(0), app.count("recognized")), (String::new(), 0));
        passed("Escape discards the dictation");
    }

    fn password(app: &Voxrilo, ours: &Fields, look: &str) {
        ours.clear(0);
        app.shortcut();
        app.wait_for("listening", 1);
        sleep(ms(1500));
        picture(&format!("indicator-{look}"), None);
        press(&[], ESCAPE);
        sleep(ms(500));
        ours.focus(2);
        app.shortcut();
        sleep(ms(2500));
        picture(&format!("card-password-{look}"), None);
        assert_eq!((ours.text(2), app.count("recognized")), (String::new(), 0));
        passed("a password field is refused");
    }

    /// Without the permission to type, Voxrilo says so and still hands over
    /// the text.
    fn permission(ours: &Fields, look: &str) {
        let config = format!("sounds = false\ntheme = \"{look}\"\n");
        let app = Voxrilo::launch("permission", &config, true);
        ours.clear(0);
        app.shortcut();
        sleep(ms(1000));
        picture(&format!("permission-card-{look}"), None);
        assert_eq!(app.count("listening"), 0, "listens without saying so first");
        app.dictate(ms(4000));
        app.wait_for("not-inserted", 1);
        sleep(ms(500));
        picture(&format!("permission-text-{look}"), None);
        assert_eq!(ours.text(0), "");
        let window = app.open_settings();
        let (left, top) = (window.area.origin.x, window.area.origin.y);
        click(left + 100.0, top + 28.0 + 64.0 + 44.0 * 6.0 + 21.0);
        sleep(ms(300));
        picture(&format!("permission-privacy-{look}"), Some(window.id));
        click(left + 100.0, top + 28.0 + 64.0 + 44.0 * 7.0 + 21.0);
        sleep(ms(300));
        let row = top + 28.0 + 108.0 + 3.0 * 66.0 + 33.0;
        click(left + window.area.size.width - 40.0 - 75.0, row);
        sleep(ms(700));
        let setup = app.window(0).unwrap();
        picture(&format!("permission-setup-{look}"), Some(setup.id));
        passed("without the permission to type, the text comes on a card");
    }

    fn shortcut_in_menu(app: &Voxrilo, ours: &Fields) {
        ours.clear(1);
        app.open_menu();
        app.dictate(ms(4000));
        app.wait_for("inserted", 1);
        sleep(ms(400));
        assert_eq!(times(&ours.text(1)), 1);
        passed("the shortcut works while the menu is open");
    }

    fn menu(app: &Voxrilo, look: &str) {
        let mut took = Vec::new();
        for round in 0..5 {
            took.push(app.open_menu());
            if round == 4 {
                picture(&format!("menu-{look}"), None);
                for _ in 0..4 {
                    press(&[], DOWN);
                }
                press(&[], RIGHT);
                sleep(ms(500));
                picture(&format!("menu-choices-{look}"), None);
                press(&[], ESCAPE);
            }
            press(&[], ESCAPE);
            sleep(ms(400));
            assert!(app.window(POP_UP).is_none(), "the menu is still open");
        }
        println!("click to menu: {took:.0?} ms");
        passed("the menu opens and closes");
    }

    fn settings(app: &Voxrilo, look: &str) {
        let pages = [
            "general",
            "shortcut",
            "microphone",
            "recognition",
            "text",
            "appearance",
            "privacy",
            "advanced",
            "about",
        ];
        let window = app.open_settings();
        let (left, top) = (window.area.origin.x, window.area.origin.y);
        for (i, page) in pages.iter().enumerate() {
            click(left + 100.0, top + 28.0 + 64.0 + 44.0 * i as f64 + 21.0);
            mouse(CGEventType::MouseMoved, left + 400.0, top + 14.0);
            sleep(ms(300));
            picture(
                &format!("settings-{}-{page}-{look}", i + 1),
                Some(window.id),
            );
        }
        press(&[], TAB);
        press(&[], TAB);
        sleep(ms(200));
        picture(&format!("settings-keyboard-{look}"), Some(window.id));
        let script = format!(
            "tell application \"System Events\" to get title of every button of window 1 of \
             (first process whose unix id is {})",
            app.process
        );
        let names = output("/usr/bin/osascript", &["-e", &script]);
        println!("buttons for VoiceOver: {names}");
        assert!(names.contains("Advanced") && names.contains("Website"));
        passed("every button has a name for VoiceOver");
    }

    /// Opens setup from the Advanced page.
    fn open_setup(app: &Voxrilo) -> Window {
        let window = app.open_settings();
        let (left, top) = (window.area.origin.x, window.area.origin.y);
        click(left + 100.0, top + 28.0 + 64.0 + 44.0 * 7.0 + 21.0);
        sleep(ms(300));
        let row = top + 28.0 + 108.0 + 3.0 * 66.0 + 33.0;
        click(left + window.area.size.width - 40.0 - 75.0, row);
        sleep(ms(700));
        app.window(0).unwrap()
    }

    /// Clicks the main button of setup.
    fn next(setup: Window) {
        let a = setup.area;
        click(
            a.origin.x + a.size.width - 48.0 - 75.0,
            a.origin.y + a.size.height - 76.0 + 22.0,
        );
        sleep(ms(700));
    }

    fn new_user() {
        let app = Voxrilo::start("new", &format!("sounds = false\n{NEW_USER}\n"));
        let setup = open_setup(&app);
        next(setup);
        picture("new-user-model", Some(setup.id));
        next(setup);
        picture("new-user-download", Some(setup.id));
        until("the model", || {
            app.folder.join(MODEL).exists().then_some(())
        });
        sleep(ms(700));
        picture("new-user-downloaded", Some(setup.id));
        next(setup);
        app.dictate(ms(4000));
        app.wait_for("inserted", 1);
        sleep(ms(500));
        picture("new-user-text", Some(setup.id));
        passed("a new user downloads a model in setup and dictates");
    }

    fn setup(app: &Voxrilo, look: &str) {
        let setup = open_setup(app);
        picture(&format!("setup-1-{look}"), Some(setup.id));
        next(setup);
        picture(&format!("setup-2-{look}"), Some(setup.id));
        next(setup);
        let inserted = app.count("inserted");
        app.dictate(ms(4000));
        app.wait_for("inserted", inserted + 1);
        sleep(ms(500));
        picture(&format!("setup-3-{look}"), Some(setup.id));
        press(&[COMMAND], KEY_A);
        press(&[COMMAND], KEY_C);
        sleep(ms(300));
        let text = output("/usr/bin/pbpaste", &[]);
        assert_eq!(times(&text), 1, "{text}");
        passed("dictation works in setup, and so do Cmd+A and Cmd+C");
        next(setup);
        assert!(app.window(0).is_none(), "setup did not close");
        passed("setup goes from start to finish");
    }

    /// Memory and processor use after a dictation, with the model unloaded.
    fn idle() {
        let app = Voxrilo::start("idle", "sounds = false\nkeep_model_seconds = 0\n");
        let id = app.process.to_string();
        let memory = || output("/usr/bin/footprint", &["-p", &id]);
        let line = |text: String| {
            let found = text
                .lines()
                .find(|l| l.contains("Footprint:"))
                .map(str::to_owned);
            found.unwrap_or(text)
        };
        sleep(ms(5000));
        println!("idle after start: {}", line(memory()));
        let used = || output("/bin/ps", &["-o", "time=,rss=", "-p", &id]);
        let before = used();
        sleep(ms(20_000));
        println!(
            "processor time and memory, 20 s apart: {before} | {}",
            used()
        );
        app.dictate(ms(3000));
        app.wait_for("recognized", 1);
        sleep(ms(3000));
        println!("idle after a dictation: {}", line(memory()));
    }

    fn report(steps: &[(u64, String)]) {
        println!("started in {} ms", steps[0].0 / 1000);
        for (from, to) in [
            ("shortcut", "indicator"),
            ("shortcut", "listening"),
            ("stop", "recorded"),
            ("stop", "recognized"),
            ("stop", "inserted"),
        ] {
            let mut start = None;
            let mut spans = Vec::new();
            for (at, name) in steps {
                if name == from {
                    start = Some(at);
                } else if name == to
                    && let Some(start) = start.take()
                {
                    spans.push((at - start) as f64 / 1000.0);
                }
            }
            println!("{from} -> {to}: {spans:.1?} ms");
        }
    }
}
