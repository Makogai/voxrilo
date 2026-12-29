//! Runs the real program with recorded speech against real Windows text fields.
//!
//! It takes over keyboard focus for about a minute and needs a desktop session,
//! the Fast and Balanced models and the whisper.cpp source tree, so it only runs on request:
//!
//!     cargo test --release -p voxrilo --test end_to_end -- --ignored --nocapture
#![cfg(windows)]

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{
            GetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
            KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_F11,
            VK_SHIFT,
        },
        WindowsAndMessaging::{
            BringWindowToTop, CreateWindowExW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
            ES_MULTILINE, ES_PASSWORD, FindWindowExW, GetDlgItem, GetForegroundWindow,
            GetSystemMetrics, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
            GetWindowThreadProcessId, IsWindow, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW,
            PostMessageW, SM_CMONITORS, SendMessageW, SendNotifyMessageW, SetForegroundWindow,
            SetWindowTextW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_COMMAND,
            WM_GETTEXT, WM_SETTEXT, WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        },
    },
};
use windows::core::{HSTRING, PCWSTR, w};

const EM_SETSEL: u32 = 0xB1;
const LIMIT: Duration = Duration::from_secs(20);

/// Lets our windows react while time passes.
fn pump(duration: Duration) {
    let until = Instant::now() + duration;
    loop {
        let mut message = MSG::default();
        // SAFETY: `message` is valid for the calls.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if Instant::now() >= until {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct TextField {
    window: HWND,
    edit: HWND,
}

impl TextField {
    /// Puts a button into the same window, and the focus on it.
    fn focus_button(&self) {
        // SAFETY: a built-in window class and constant strings.
        let button = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Button"),
                WS_CHILD | WS_VISIBLE,
                10,
                102,
                80,
                20,
                Some(self.window),
                None,
                None,
                None,
            )
        };
        self.focus();
        // SAFETY: our own control.
        unsafe { SetFocus(Some(button.unwrap())).unwrap() };
        pump(Duration::from_millis(100));
    }

    fn new(password: bool) -> Self {
        let kind = if password { ES_PASSWORD } else { ES_MULTILINE };
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE((kind | ES_AUTOHSCROLL) as u32);
        // SAFETY: built-in window classes and constant strings.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOPMOST,
                w!("STATIC"),
                w!("Voxrilo test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                80,
                80,
                620,
                160,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                None,
                style,
                10,
                10,
                580,
                90,
                Some(window),
                None,
                None,
                None,
            )
            .unwrap();
            Self { window, edit }
        }
    }

    /// A text field that is a window by itself. The bare window around the
    /// other ones does not give the focus back to its field, as apps do.
    fn alone() -> Self {
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE as u32);
        let (x, y, w, h) = (80, 80, 620, 160);
        // SAFETY: a built-in window class and constant strings.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                w!("EDIT"),
                None,
                style,
                x,
                y,
                w,
                h,
                None,
                None,
                None,
                None,
            )
        };
        let window = window.unwrap();
        Self {
            window,
            edit: window,
        }
    }

    fn focus(&self) {
        // SAFETY: Windows lets a process take the foreground while its input is
        // attached to the thread that has it.
        unsafe {
            let (front, own) = (
                GetWindowThreadProcessId(GetForegroundWindow(), None),
                GetCurrentThreadId(),
            );
            let _ = AttachThreadInput(own, front, true);
            let _ = BringWindowToTop(self.window);
            let _ = SetForegroundWindow(self.window);
            let _ = SetFocus(Some(self.edit));
            let _ = AttachThreadInput(own, front, false);
            pump(Duration::from_millis(150));
            assert_eq!(
                GetForegroundWindow(),
                self.window,
                "could not focus the test window"
            );
            assert_eq!(GetFocus(), self.edit);
        }
    }

    fn set(&self, text: &str, selection: (usize, isize)) {
        // SAFETY: our own control.
        unsafe {
            SetWindowTextW(self.edit, &HSTRING::from(text)).unwrap();
            SendMessageW(
                self.edit,
                EM_SETSEL,
                Some(WPARAM(selection.0)),
                Some(LPARAM(selection.1)),
            );
        }
    }

    fn text(&self) -> String {
        // SAFETY: the buffer has room for the text and its terminator.
        unsafe {
            let mut buffer = vec![0; GetWindowTextLengthW(self.edit) as usize + 1];
            let len = GetWindowTextW(self.edit, &mut buffer) as usize;
            String::from_utf16(&buffer[..len]).unwrap()
        }
    }
}

impl Drop for TextField {
    fn drop(&mut self) {
        // SAFETY: created by this thread.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

fn press(keys: &[VIRTUAL_KEY]) {
    let event = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let down = keys.iter().map(|k| event(*k, KEYBD_EVENT_FLAGS(0)));
    // SAFETY: the size matches the element type.
    unsafe { SendInput(&down.collect::<Vec<_>>(), size_of::<INPUT>() as i32) };
    pump(Duration::from_millis(60));
    let up = keys.iter().rev().map(|k| event(*k, KEYEVENTF_KEYUP));
    // SAFETY: as above.
    unsafe { SendInput(&up.collect::<Vec<_>>(), size_of::<INPUT>() as i32) };
}

const SHORTCUT: [VIRTUAL_KEY; 3] = [VK_CONTROL, VK_SHIFT, VK_F11];

/// The program to test: this build, or a downloaded one named by `VOXRILO_EXE`.
fn program() -> PathBuf {
    std::env::var_os("VOXRILO_EXE")
        .map_or_else(|| env!("CARGO_BIN_EXE_voxrilo").into(), PathBuf::from)
}

/// In the settings of a test: starts without a speech model.
const NEW_USER: &str = "# new user";

struct Voxrilo {
    process: Child,
    folder: PathBuf,
}

impl Voxrilo {
    fn start(fixture: &Path, name: &str, model: &str, more: &str) -> Self {
        let file = match model {
            "fast" => "ggml-base-q5_1.bin",
            _ => "ggml-small-q8_0.bin",
        };
        let installed = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
            .join("Voxrilo/models")
            .join(file);
        let folder =
            std::env::temp_dir().join(format!("voxrilo-e2e-{}-{name}", std::process::id()));
        fs::create_dir_all(folder.join("models")).unwrap();
        if !more.contains(NEW_USER) {
            fs::hard_link(&installed, folder.join("models").join(file))
                .expect("install the Fast and Balanced models first");
        }
        // The sounds would only disturb. One test leaves them on.
        let quiet = if more.contains("sounds") {
            ""
        } else {
            "sounds = false\n"
        };
        let config = "shortcut = \"Ctrl+Shift+F11\"\nlanguage = \"en\"\ntrailing_space = false\n";
        fs::write(
            folder.join("config.toml"),
            format!("model = \"{model}\"\n{config}{quiet}{more}"),
        )
        .unwrap();
        let process = Command::new(program())
            .arg("--data-dir")
            .arg(&folder)
            .arg("--fixture")
            .arg(fixture)
            .arg("--trace")
            .arg(folder.join("trace.txt"))
            .spawn()
            .unwrap();
        let app = Self { process, folder };
        app.wait_for("ready", 1);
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
        let until = Instant::now() + LIMIT;
        while self.count(step) < times {
            assert!(Instant::now() < until, "no `{step}` in {:?}", self.steps());
            pump(Duration::from_millis(20));
        }
    }

    /// Dictates for a while and stops.
    fn dictate(&self, seconds: f32) {
        let before = self.count("listening");
        press(&SHORTCUT);
        self.wait_for("listening", before + 1);
        pump(Duration::from_secs_f32(seconds));
        press(&SHORTCUT);
    }
}

impl Drop for Voxrilo {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn speech() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../third_party/whisper.cpp/samples/jfk.wav")
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn dictation_reaches_the_right_field_and_no_other() {
    let app = Voxrilo::start(&speech(), "speech", "fast", "");
    let field = TextField::new(false);

    // Text lands at the caret, replacing the selection and nothing else.
    for round in 1..=3 {
        field.set("[old]", (1, 4));
        field.focus();
        app.dictate(4.0);
        app.wait_for("inserted", round);
        pump(Duration::from_millis(200));
        let text = field.text();
        assert!(
            text.starts_with('[') && text.ends_with(']') && !text.contains("old"),
            "{text}"
        );
        assert_eq!(
            text.to_lowercase().matches("my fellow americans").count(),
            1,
            "{text}"
        );
        println!("round {round}: {text}");
    }

    // Focus moves to another window while the text is being recognized.
    let other = TextField::new(false);
    field.set("", (0, 0));
    field.focus();
    app.dictate(4.0);
    other.focus();
    app.wait_for("not-inserted", 1);
    pump(Duration::from_millis(200));
    assert_eq!((field.text(), other.text()), (String::new(), String::new()));
    println!("changed window: nothing typed");

    // Escape discards the session.
    field.focus();
    let recognized = app.count("recognized");
    press(&SHORTCUT);
    app.wait_for("listening", 5);
    pump(Duration::from_secs(1));
    press(&[VK_ESCAPE]);
    pump(Duration::from_secs(1));
    assert_eq!(
        (field.text(), app.count("recognized")),
        (String::new(), recognized)
    );
    println!("cancelled: nothing typed");

    // Dictation into a password field ends by itself.
    let secret = TextField::new(true);
    secret.focus();
    press(&SHORTCUT);
    pump(Duration::from_secs(3));
    assert_eq!(
        (secret.text(), app.count("recognized")),
        (String::new(), recognized)
    );
    println!("password field: refused");

    report(&app.steps());
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn silence_types_nothing() {
    let folder = std::env::temp_dir().join(format!("voxrilo-e2e-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let wav = folder.join("silence.wav");
    let mut bytes =
        b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data"
            .to_vec();
    bytes.extend(3200_u32.to_le_bytes());
    bytes.extend([0; 3200]);
    fs::write(&wav, bytes).unwrap();
    {
        let app = Voxrilo::start(&wav, "silence", "fast", "");
        let field = TextField::new(false);
        field.focus();
        app.dictate(1.5);
        app.wait_for("recorded", 1);
        pump(Duration::from_millis(500));
        assert_eq!((field.text(), app.count("recognized")), (String::new(), 0));
    }
    let _ = fs::remove_dir_all(&folder);
}

const WHOLE: &str = "and so my fellow americans ask not what your country can do for you \
                     ask what you can do for your country";

fn words(text: &str) -> String {
    let letters: String = text
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    letters
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn one_press_is_enough() {
    let app = Voxrilo::start(&speech(), "one-press", "balanced", "sounds = true\n");
    let field = TextField::new(false);
    field.focus();
    press(&SHORTCUT);
    app.wait_for("inserted", 1);
    pump(Duration::from_millis(200));
    println!("{}", field.text());
    assert_eq!(words(&field.text()), WHOLE);
    report(&app.steps());
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn the_shortcut_works_while_the_menu_is_open() {
    let app = Voxrilo::start(&speech(), "menu", "balanced", "");
    let field = TextField::alone();
    field.focus();
    let hidden = window_of(&app, w!("VoxriloWindow"));
    // A click on the tray icon, sent the way the taskbar does it.
    // SAFETY: a plain message.
    unsafe { SendNotifyMessageW(hidden, WM_APP + 1, WPARAM(0), LPARAM(0x400)).unwrap() };
    let menu = window_of(&app, w!("VoxriloMenu"));
    pump(Duration::from_millis(300));
    press(&SHORTCUT);
    app.wait_for("inserted", 1);
    pump(Duration::from_millis(200));
    // SAFETY: a plain query.
    assert!(!unsafe { IsWindow(Some(menu)) }.as_bool(), "still open");
    assert_eq!(words(&field.text()), WHOLE);

    // The keyboard: Up from the top goes to the last entry, which quits.
    // SAFETY: as above.
    unsafe { SendNotifyMessageW(hidden, WM_APP + 1, WPARAM(0), LPARAM(0x400)).unwrap() };
    let menu = window_of(&app, w!("VoxriloMenu"));
    for key in [0x26, 0x0D] {
        // SAFETY: as above.
        unsafe { PostMessageW(Some(menu), 0x100, WPARAM(key), LPARAM(0)).unwrap() };
    }
    pump(Duration::from_millis(500));
    // SAFETY: a plain query.
    assert!(!unsafe { IsWindow(Some(hidden)) }.as_bool(), "did not quit");
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn words_appear_while_speaking() {
    let app = Voxrilo::start(&speech(), "live", "balanced", "typing = \"as-i-speak\"\n");
    let field = TextField::new(false);
    field.focus();
    press(&SHORTCUT);
    // Slow computers manage only one part before the end.
    app.wait_for("typed", 1);
    assert_eq!(app.count("stop"), 0, "typed only after the end");
    app.wait_for("inserted", 1);
    pump(Duration::from_millis(200));
    println!("{}", field.text());
    assert_eq!(words(&field.text()), WHOLE);

    // Nothing may reach another window, and nothing may be typed twice.
    let other = TextField::new(false);
    field.set("", (0, 0));
    field.focus();
    let typed = app.count("typed");
    press(&SHORTCUT);
    app.wait_for("typed", typed + 1);
    other.focus();
    let before = field.text();
    app.wait_for("stop", 2);
    app.wait_for("not-inserted", 2);
    pump(Duration::from_millis(300));
    assert_eq!((field.text(), other.text()), (before, String::new()));
    println!("changed window while typing along: nothing typed there");
    for (at, step) in app.steps() {
        println!("{:>7} ms {step}", at / 1000);
    }
}

/// The visible windows of the program that float above everything.
fn floating(app: &Voxrilo) -> Vec<RECT> {
    let (mut last, mut places) = (None, Vec::new());
    // SAFETY: plain queries with a constant class name and valid buffers.
    while let Ok(found) = unsafe { FindWindowExW(None, last, w!("VoxriloWindow"), None) } {
        let (mut process, mut place) = (0, RECT::default());
        // SAFETY: as above.
        let visible = unsafe {
            GetWindowThreadProcessId(found, Some(&mut process));
            GetWindowRect(found, &mut place).unwrap();
            IsWindowVisible(found).as_bool()
        };
        if visible && process == app.process.id() {
            places.push(place);
        }
        last = Some(found);
    }
    places
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn the_indicator_is_on_every_monitor() {
    let app = Voxrilo::start(&speech(), "monitors", "fast", "");
    let field = TextField::new(false);
    field.focus();
    press(&SHORTCUT);
    app.wait_for("listening", 1);
    pump(Duration::from_millis(500));
    let places = floating(&app);
    // SAFETY: plain queries.
    let count = unsafe { GetSystemMetrics(SM_CMONITORS) } as usize;
    let monitors: HashSet<isize> = places
        .iter()
        // SAFETY: as above.
        .map(|p| unsafe { MonitorFromRect(p, MONITOR_DEFAULTTONULL) }.0 as isize)
        .collect();
    assert_eq!((places.len(), monitors.len()), (count, count), "{places:?}");
    assert!(!monitors.contains(&0), "{places:?}");
    println!("{count} monitors: {places:?}");
    press(&SHORTCUT);
    app.wait_for("inserted", 1);
    pump(Duration::from_millis(500));
    assert_eq!(floating(&app), []);

    // The card with buttons is on one monitor only.
    field.focus_button();
    app.dictate(2.0);
    app.wait_for("not-inserted", 1);
    pump(Duration::from_millis(500));
    assert_eq!(floating(&app).len(), 1);
}

/// What the card says, as screen readers get it.
fn card(app: &Voxrilo) -> String {
    let mut last = None;
    // SAFETY: plain queries with a constant class name and a valid buffer.
    while let Ok(found) = unsafe { FindWindowExW(None, last, w!("VoxriloWindow"), None) } {
        let (mut process, mut buffer) = (0, [0; 1000]);
        // SAFETY: as above.
        let len = unsafe {
            GetWindowThreadProcessId(found, Some(&mut process));
            GetWindowTextW(found, &mut buffer)
        };
        let title = String::from_utf16_lossy(&buffer[..len as usize]);
        if process == app.process.id() && title.starts_with("Voxrilo: ") {
            return words(&title);
        }
        last = Some(found);
    }
    String::new()
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn words_survive_without_a_text_field() {
    let app = Voxrilo::start(
        &speech(),
        "nowhere",
        "balanced",
        "typing = \"as-i-speak\"\n",
    );
    let field = TextField::new(false);

    // Never in a text field: everything is offered at the end.
    field.focus_button();
    press(&SHORTCUT);
    app.wait_for("recognized", 1);
    pump(Duration::from_millis(500));
    assert_eq!((app.count("typed"), app.count("inserted")), (0, 0));
    assert!(card(&app).ends_with(WHOLE), "{}", card(&app));
    println!("no text field: {}", card(&app));

    // Into the field while speaking: it gets everything, from the first word.
    let missed = app.count("not-inserted");
    field.focus_button();
    press(&SHORTCUT);
    app.wait_for("not-inserted", missed + 1);
    field.focus();
    app.wait_for("typed", 1);
    assert_eq!(app.count("stop"), 1, "typed only after the end");
    app.wait_for("inserted", 1);
    pump(Duration::from_millis(500));
    assert_eq!(words(&field.text()), WHOLE);
    // The words of the first session are still on offer.
    assert!(card(&app).ends_with(WHOLE), "{}", card(&app));
    println!("clicked into the field while speaking: {}", field.text());
}

/// Waits for a window of the program.
fn window_of(app: &Voxrilo, class: PCWSTR) -> HWND {
    let until = Instant::now() + LIMIT;
    loop {
        let mut last = None;
        // SAFETY: constant class names.
        while let Ok(found) = unsafe { FindWindowExW(None, last, class, None) } {
            let mut process = 0;
            // SAFETY: a plain query.
            unsafe { GetWindowThreadProcessId(found, Some(&mut process)) };
            if process == app.process.id() {
                return found;
            }
            last = Some(found);
        }
        assert!(Instant::now() < until, "the window did not open");
        pump(Duration::from_millis(20));
    }
}

/// As in `pages::id`.
mod button {
    pub const PAGE_TEXT: usize = 14;
    pub const PUNCTUATION: usize = 50;
    pub const PAGE_GENERAL: usize = 10;
    pub const REPLACEMENTS: i32 = 87;
    pub const SETUP: usize = 91;
    pub const NEXT: usize = 95;
    pub const TRY: i32 = 97;
}

fn click(panel: HWND, id: usize) {
    // SAFETY: what Windows sends when a button is pressed.
    unsafe { PostMessageW(Some(panel), WM_COMMAND, WPARAM(id), LPARAM(1)).unwrap() };
    pump(Duration::from_millis(250));
}

#[test]
#[ignore = "takes over the keyboard focus; see the top of this file"]
fn settings_and_setup_work_from_start_to_finish() {
    let app = Voxrilo::start(&speech(), "panel", "balanced", "");
    let hidden = window_of(&app, w!("VoxriloWindow"));
    // What a second start of the program sends: opens the settings.
    // SAFETY: a plain message.
    unsafe { PostMessageW(Some(hidden), WM_APP + 2, WPARAM(0), LPARAM(0)).unwrap() };
    let panel = window_of(&app, w!("VoxriloPanel"));
    pump(Duration::from_millis(300));

    click(panel, button::PAGE_TEXT);
    click(panel, button::PUNCTUATION);
    // SAFETY: the text is copied by Windows before the call returns.
    unsafe {
        let list = GetDlgItem(Some(panel), button::REPLACEMENTS).unwrap();
        let text = HSTRING::from("fellow americans = people");
        SendMessageW(list, WM_SETTEXT, None, Some(LPARAM(text.as_ptr() as isize)));
    }
    click(panel, button::PAGE_GENERAL);
    let config = fs::read_to_string(app.folder.join("config.toml")).unwrap();
    assert!(config.contains("punctuation = false"), "{config}");
    assert!(config.contains("fellow americans"), "{config}");

    click(panel, button::SETUP);
    click(panel, button::NEXT);
    click(panel, button::NEXT);
    // Windows lets only the program in front pass the focus on.
    let ours = TextField::new(false);
    ours.focus();
    // SAFETY: plain calls with the window of the program under test.
    let field = unsafe {
        let _ = SetForegroundWindow(panel);
        GetDlgItem(Some(panel), button::TRY).expect("the last step has a text box")
    };
    pump(Duration::from_millis(300));
    // Otherwise the text would end up in an app of whoever runs this.
    // SAFETY: a plain query.
    assert_eq!(
        unsafe { GetForegroundWindow() },
        panel,
        "setup is not in front"
    );
    press(&SHORTCUT);
    app.wait_for("inserted", 1);
    let expected = "And so my people ask not what your country can do for you ask what you can do \
                    for your country";
    let read = || {
        let mut buffer = [0_u16; 256];
        // SAFETY: the length matches the buffer.
        let len = unsafe {
            let (size, at) = (WPARAM(buffer.len()), LPARAM(buffer.as_mut_ptr() as isize));
            SendMessageW(field, WM_GETTEXT, Some(size), Some(at)).0
        };
        String::from_utf16_lossy(&buffer[..len as usize])
    };
    // A busy computer takes a moment to show all letters.
    let started = Instant::now();
    while read() != expected && started.elapsed() < Duration::from_secs(3) {
        pump(Duration::from_millis(20));
    }
    println!("complete after {:?}", started.elapsed());
    pump(Duration::from_millis(300));
    assert_eq!(read(), expected);
    click(panel, button::NEXT);
    // SAFETY: a plain query.
    assert!(
        !unsafe { IsWindow(Some(panel)) }.as_bool(),
        "setup did not close"
    );
}

#[test]
#[ignore = "downloads 60 MB and opens windows; see the top of this file"]
fn a_new_user_can_download_a_model() {
    let app = Voxrilo::start(&speech(), "new", "fast", NEW_USER);
    let hidden = window_of(&app, w!("VoxriloWindow"));
    // SAFETY: a plain message, as in the test above.
    unsafe { PostMessageW(Some(hidden), WM_APP + 2, WPARAM(0), LPARAM(0)).unwrap() };
    let panel = window_of(&app, w!("VoxriloPanel"));
    click(panel, button::SETUP);
    click(panel, button::NEXT);
    // The second step downloads the model.
    click(panel, button::NEXT);
    let model = app.folder.join("models/ggml-base-q5_1.bin");
    let until = Instant::now() + Duration::from_secs(90);
    while !model.exists() {
        assert!(Instant::now() < until, "the model was not downloaded");
        pump(Duration::from_millis(100));
    }
    pump(Duration::from_millis(500));
    click(panel, button::NEXT);
    // SAFETY: a plain query.
    let ready = unsafe { GetDlgItem(Some(panel), button::TRY) }.is_ok();
    assert!(ready, "setup did not go on after the download");
}

fn report(steps: &[(u64, String)]) {
    let pairs = [
        ("shortcut", "indicator"),
        ("shortcut", "listening"),
        ("stop", "recorded"),
        ("recorded", "recognized"),
        ("recognized", "inserted"),
        ("stop", "inserted"),
    ];
    let mut seen: HashMap<&str, u64> = HashMap::new();
    let mut spans: HashMap<(&str, &str), Vec<f64>> = HashMap::new();
    println!("started in {} ms", steps[0].0 / 1000);
    for (at, name) in steps {
        for (from, to) in pairs {
            if name == to
                && let Some(start) = seen.get(from)
            {
                spans
                    .entry((from, to))
                    .or_default()
                    .push((at - start) as f64 / 1000.0);
            }
        }
        if name == "not-inserted" {
            seen.remove("stop");
        }
        seen.insert(name, *at);
    }
    for (from, to) in pairs {
        println!(
            "{from} -> {to}: {:.1?} ms",
            spans.get(&(from, to)).unwrap_or(&Vec::new())
        );
    }
}
