//! Message loop, timers and process setup.
//!
//! Everything that happens only queues an event. The application handles them
//! between messages, so it is never re-entered.

use crate::{
    base_folder, clipboard, desktop,
    display::{self, display},
    error::Result,
    hotkey, insert, keys, menu, overlay, panel, portal,
};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    fd::{BorrowedFd, OwnedFd},
    fs::{FlockOperation, flock},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{IsTerminal, Write},
    os::{fd::AsFd, unix::net::UnixDatagram},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use x11rb::protocol::Event;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    /// Another thread has news.
    Wake,
    Hotkey(i32),
    Timer(usize),
    TrayMenu,
    /// An entry of a menu was chosen.
    MenuChosen(u32),
    /// Never sent here: the tray icon comes back by itself.
    TaskbarCreated,
    /// A click in the overlay, in window pixels.
    OverlayClick(i32, i32),
    /// The computer is going to sleep or the screen was locked.
    Suspending,
    SessionEnding,
    /// The user started Voxrilo while it was already running.
    SecondInstance,
    /// `voxrilo --toggle`, or a middle click on the tray icon.
    Toggle,
    /// Something about this desktop that the user should know.
    Trouble(Trouble),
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
    /// The scale or the theme changed.
    PanelRescaled,
    PanelClosed,
}

/// What a desktop may not offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    NoShortcuts,
    ShortcutRefused,
    NoTyping,
    TypingRefused,
}

impl Trouble {
    /// Title and explanation.
    pub fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::NoShortcuts => (
                "This desktop has no shortcuts for apps",
                "In its keyboard settings, add a shortcut that runs: voxrilo --toggle",
            ),
            Self::ShortcutRefused => (
                "The shortcut was not allowed",
                "Allow it when you start Voxrilo again, or add a shortcut that runs \
                 voxrilo --toggle in the keyboard settings.",
            ),
            Self::NoTyping => (
                "This desktop does not let apps type",
                "Voxrilo shows your text for copying instead.",
            ),
            Self::TypingRefused => (
                "Typing was not allowed",
                "Voxrilo shows your text for copying. To allow it, start Voxrilo again.",
            ),
        }
    }
}

static EVENTS: Mutex<VecDeque<UiEvent>> = Mutex::new(VecDeque::new());
static WAKE: LazyLock<OwnedFd> = LazyLock::new(|| {
    eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC).expect("no event descriptor")
});
/// The system asked the process to end.
static END: AtomicBool = AtomicBool::new(false);

/// Can be called from every thread.
pub(crate) fn push_event(event: UiEvent) {
    {
        let mut events = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
        // One wake-up is enough: its handler reads everything pending.
        if event != UiEvent::Wake || events.back() != Some(&UiEvent::Wake) {
            events.push_back(event);
        }
    }
    let _ = rustix::io::write(&*WAKE, &1_u64.to_ne_bytes());
}

pub(crate) fn next_event() -> Option<UiEvent> {
    EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .pop_front()
}

/// Call before creating any window.
pub fn prepare_process() {
    extern "C" fn end(_: libc::c_int) {
        END.store(true, Ordering::Relaxed);
        // Writing to a descriptor is allowed in a signal handler.
        let _ = rustix::io::write(&*WAKE, &1_u64.to_ne_bytes());
    }
    crate::canvas::load_fonts();
    LazyLock::force(&WAKE);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only touches an atomic and a descriptor that is
        // already open and never closed.
        unsafe { libc::signal(signal, end as *const () as libc::sighandler_t) };
    }
}

struct Timer {
    id: usize,
    interval: Duration,
    due: Instant,
}

thread_local! {
    static TIMERS: RefCell<Vec<Timer>> = const { RefCell::new(Vec::new()) };
}

/// Runs until `handle` returns false.
pub fn run_message_loop(mut handle: impl FnMut(UiEvent) -> bool) -> Result<()> {
    loop {
        while let Some(event) = next_event() {
            if !handle(event) {
                return Ok(());
            }
        }
        if END.load(Ordering::Relaxed) {
            handle(UiEvent::SessionEnding);
            return Ok(());
        }
        turn()?;
    }
}

/// Handles what the X server sent, or waits for something to happen.
pub(crate) fn turn() -> Result<()> {
    let display = display()?;
    let next_frame = animate();
    display.flush()?;
    // Replies can bring events along, so this comes before waiting.
    let mut any = false;
    while let Some(event) = display.poll()? {
        dispatch(&event);
        any = true;
    }
    let waiting = !EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty();
    if any || waiting {
        return Ok(());
    }
    wait(display.fd(), next_frame)
}

/// Waits for a message, a wake-up or the next timer.
fn wait(messages: BorrowedFd<'_>, next_frame: Option<Instant>) -> Result<()> {
    let next_timer = TIMERS.with_borrow(|timers| timers.iter().map(|t| t.due).min());
    let until = next_timer.into_iter().chain(next_frame).min();
    let timeout = until.map(|until| {
        let left = until.saturating_duration_since(Instant::now());
        Timespec {
            tv_sec: left.as_secs() as i64,
            tv_nsec: left.subsec_nanos().into(),
        }
    });
    let mut sources = [
        PollFd::from_borrowed_fd(messages, PollFlags::IN),
        PollFd::from_borrowed_fd(WAKE.as_fd(), PollFlags::IN),
    ];
    match poll(&mut sources, timeout.as_ref()) {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(e) => return Err(e.into()),
    }
    if sources[1].revents().contains(PollFlags::IN) {
        let _ = rustix::io::read(&*WAKE, &mut [0_u8; 8]);
    }
    let now = Instant::now();
    TIMERS.with_borrow_mut(|timers| {
        for timer in timers.iter_mut().filter(|t| t.due <= now) {
            timer.due = now + timer.interval;
            push_event(UiEvent::Timer(timer.id));
        }
    });
    Ok(())
}

/// Moves everything that is moving. Returns when it wants to be called again.
fn animate() -> Option<Instant> {
    let now = Instant::now();
    let next = [
        overlay::animate(now),
        panel::animate(now),
        insert::tidy_up(now),
    ];
    next.into_iter().flatten().min()
}

/// Hands a message to the part that owns the window.
fn dispatch(event: &Event) {
    match event {
        Event::MappingNotify(_) => keys::reload(),
        // Mostly about windows that were closed meanwhile.
        Event::Error(_) => {}
        _ => {
            let _ = hotkey::on_event(event)
                || menu::on_event(event)
                || overlay::on_event(event)
                || clipboard::on_event(event)
                || display::on_event(event)
                || panel::on_event(event);
        }
    }
}

/// Stands for the app on this desktop. The name comes from Windows, where a
/// window receives these messages.
pub struct HiddenWindow(());

/// Something to pass around; nothing on Linux needs it.
#[derive(Debug, Clone, Copy)]
pub struct Handle(());

impl HiddenWindow {
    pub fn new() -> Result<Self> {
        display()?;
        desktop::watch();
        if crate::on_wayland() {
            portal::prepare_typing();
        }
        Ok(Self(()))
    }

    pub fn handle(&self) -> Handle {
        Handle(())
    }

    pub fn waker(&self) -> Waker {
        Waker(())
    }

    /// Repeats until it is stopped.
    pub fn start_timer(&self, id: usize, interval_ms: u32) {
        self.stop_timer(id);
        let interval = Duration::from_millis(interval_ms.into());
        TIMERS.with_borrow_mut(|timers| {
            timers.push(Timer {
                id,
                interval,
                due: Instant::now() + interval,
            });
        });
    }

    pub fn stop_timer(&self, id: usize) {
        TIMERS.with_borrow_mut(|timers| timers.retain(|t| t.id != id));
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        insert::restore_keyboard();
        clipboard::hand_over();
        desktop::stop_watching();
    }
}

/// Lets other threads wake the message loop.
#[derive(Clone, Copy)]
pub struct Waker(());

impl Waker {
    pub fn wake(&self) {
        push_event(UiEvent::Wake);
    }
}

/// Held for the life of the process, so that only one Voxrilo runs per user.
pub struct SingleInstance {
    _lock: File,
    socket: PathBuf,
}

/// Private to the user, and normally emptied after signing out.
fn runtime_folder() -> Result<PathBuf> {
    if let Some(folder) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && folder.is_absolute()
    {
        return Ok(folder);
    }
    let folder = base_folder("XDG_CACHE_HOME", ".cache")?.join("voxrilo");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn send(message: &[u8]) -> bool {
    let sent = runtime_folder().ok().and_then(|folder| {
        let socket = UnixDatagram::unbound().ok()?;
        socket.send_to(message, folder.join("voxrilo.sock")).ok()
    });
    sent.is_some()
}

impl SingleInstance {
    /// Returns `None`, after notifying it, if Voxrilo is already running.
    pub fn acquire() -> Result<Option<Self>> {
        let folder = runtime_folder()?;
        let lock = File::create(folder.join("voxrilo.lock"))?;
        if flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
            send(b"show");
            return Ok(None);
        }
        let socket = folder.join("voxrilo.sock");
        // Left over from a copy that ended abruptly. The lock is ours.
        let _ = std::fs::remove_file(&socket);
        let messages = UnixDatagram::bind(&socket)?;
        thread::Builder::new()
            .name("voxrilo-messages".into())
            .spawn(move || {
                let mut buffer = [0; 16];
                while let Ok(count) = messages.recv(&mut buffer) {
                    match &buffer[..count] {
                        b"show" => push_event(UiEvent::SecondInstance),
                        b"toggle" => {
                            // The user has a shortcut of their own.
                            portal::remember_own_shortcut();
                            push_event(UiEvent::Toggle);
                        }
                        b"quit" => push_event(UiEvent::SessionEnding),
                        _ => {}
                    }
                }
            })?;
        Ok(Some(Self {
            _lock: lock,
            socket,
        }))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// Asks a running copy to start or stop dictating. False if there is none.
pub fn toggle_running_copy() -> bool {
    send(b"toggle")
}

/// Asks a running copy to quit and waits up to five seconds for it.
pub fn quit_running_copy() -> bool {
    let Ok(folder) = runtime_folder() else {
        return true;
    };
    for _ in 0..50 {
        let free = File::create(folder.join("voxrilo.lock"))
            .is_ok_and(|lock| flock(&lock, FlockOperation::NonBlockingLockExclusive).is_ok());
        if free {
            return true;
        }
        send(b"quit");
        thread::sleep(Duration::from_millis(100));
    }
    false
}

/// `None` to cancel, else whether to delete settings and models too.
pub fn ask_before_uninstall() -> Option<bool> {
    const TITLE: &str = "Remove Voxrilo from this account?";
    const BODY: &str = "Settings and downloaded speech models can stay for later.";
    if std::io::stdin().is_terminal() {
        print!("{TITLE} {BODY}\n[k]eep them, [d]elete them too, or [c]ancel? ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok()?;
        return match answer.trim().to_ascii_lowercase().as_str() {
            "k" | "keep" => Some(false),
            "d" | "delete" => Some(true),
            _ => None,
        };
    }
    prepare_process();
    match overlay::ask(TITLE, BODY, &["Remove", "Remove with models", "Cancel"]) {
        Ok(0) => Some(false),
        Ok(1) => Some(true),
        _ => None,
    }
}

/// For failures before the overlay and tray exist.
pub fn show_fatal_error(message: &str) {
    eprintln!("{message}");
    if !std::io::stderr().is_terminal() {
        let _ = overlay::ask("Voxrilo has to stop", message, &["OK"]);
    }
}

/// Opens a file, folder or web address in its default app.
pub fn open_with_shell(path: &Path) {
    let started = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        // Collects its exit status, or it would stay as a zombie.
        Ok(mut child) => drop(thread::spawn(move || child.wait())),
        Err(e) => eprintln!("xdg-open: {e}"),
    }
}
