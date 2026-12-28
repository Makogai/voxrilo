//! Window class, message loop and process setup.
//!
//! Window procedures only queue events. The application handles them between
//! messages, so it is never re-entered from inside a Win32 call.

use crate::wide;
use std::{cell::RefCell, collections::VecDeque, path::Path, sync::Once};
use windows::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
        WPARAM,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification},
        Threading::{CreateMutexW, GetCurrentThreadId},
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Shell::{NIN_SELECT, ShellExecuteW},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
            GetMessageW, IDC_ARROW, IDNO, IDYES, KillTimer, LoadCursorW, MA_NOACTIVATE,
            MB_ICONERROR, MB_ICONQUESTION, MB_YESNOCANCEL, MSG, MessageBoxW, PBT_APMSUSPEND,
            PostMessageW, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW,
            SW_SHOWNORMAL, SetTimer, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
            WM_CONTEXTMENU, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NULL,
            WM_POWERBROADCAST, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
        },
    },
};
use windows::core::{PCWSTR, Result, w};

pub(crate) const CLASS: PCWSTR = w!("VoxriloWindow");
const TITLE: PCWSTR = w!("Voxrilo");
const WM_WAKE: u32 = WM_APP;
pub(crate) const WM_TRAY: u32 = WM_APP + 1;
const WM_SECOND_INSTANCE: u32 = WM_APP + 2;
const WM_QUIT_REQUEST: u32 = WM_APP + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    /// Another thread has news.
    Wake,
    Hotkey(i32),
    Timer(usize),
    TrayMenu,
    /// An entry of a menu was chosen.
    MenuChosen(u32),
    /// Explorer restarted and forgot our icon.
    TaskbarCreated,
    /// A click in the overlay, in window pixels.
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
    /// The panel moved to a display with another scale.
    PanelRescaled,
    PanelClosed,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<UiEvent>> = const { RefCell::new(VecDeque::new()) };
    static TASKBAR_CREATED: u32 = {
        // SAFETY: constant string.
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
    };
}

/// Call before creating any window.
pub fn prepare_process() {
    // SAFETY: no windows exist yet. Fails only if already set, which is fine.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Runs until `handle` returns false.
pub fn run_message_loop(mut handle: impl FnMut(UiEvent) -> bool) -> Result<()> {
    let mut message = MSG::default();
    loop {
        while let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
            if !handle(event) {
                return Ok(());
            }
        }
        // SAFETY: `message` is valid; -1 signals an error.
        unsafe {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread()),
                0 => return Ok(()),
                _ if crate::panel::filter(&message) => {}
                _ => {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
}

pub(crate) fn push_event(event: UiEvent) {
    EVENTS.with_borrow_mut(|events| {
        // One wake-up is enough: its handler reads everything pending.
        if event != UiEvent::Wake || events.back() != Some(&UiEvent::Wake) {
            events.push_back(event);
        }
    });
    // Windows sends some messages, such as clicks on the tray icon, straight to
    // the window procedure. `GetMessageW` does not return for those, so the
    // event would wait for the next ordinary message.
    // SAFETY: a message without content to our own thread.
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) };
}

pub(crate) fn instance() -> Result<HINSTANCE> {
    // SAFETY: asks for the running program itself.
    Ok(unsafe { GetModuleHandleW(None)? }.into())
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let low = lparam.0 as u32 & 0xFFFF;
    let event = match message {
        WM_WAKE => Some(UiEvent::Wake),
        WM_SECOND_INSTANCE => Some(UiEvent::SecondInstance),
        WM_HOTKEY => Some(UiEvent::Hotkey(wparam.0 as i32)),
        WM_TIMER => Some(UiEvent::Timer(wparam.0)),
        // Enter on the icon arrives as NIN_SELECT plus one.
        WM_TRAY if [WM_CONTEXTMENU, NIN_SELECT, NIN_SELECT + 1].contains(&low) => {
            Some(UiEvent::TrayMenu)
        }
        WM_LBUTTONUP => {
            let y = (lparam.0 >> 16) as i16;
            Some(UiEvent::OverlayClick(i32::from(low as i16), i32::from(y)))
        }
        WM_POWERBROADCAST if wparam.0 == PBT_APMSUSPEND as usize => Some(UiEvent::Suspending),
        WM_WTSSESSION_CHANGE if wparam.0 == WTS_SESSION_LOCK as usize => Some(UiEvent::Suspending),
        WM_ENDSESSION if wparam.0 != 0 => Some(UiEvent::SessionEnding),
        WM_QUIT_REQUEST => Some(UiEvent::SessionEnding),
        m if m == TASKBAR_CREATED.with(|m| *m) => Some(UiEvent::TaskbarCreated),
        _ => None,
    };
    if let Some(event) = event {
        push_event(event);
        return LRESULT(0);
    }
    if message == WM_MOUSEACTIVATE {
        // Clicking the overlay must leave the focus in the user's app.
        return LRESULT(MA_NOACTIVATE as isize);
    }
    // SAFETY: forwards the arguments unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

pub(crate) fn create_window(ex_style: WINDOW_EX_STYLE, style: WINDOW_STYLE) -> Result<HWND> {
    static REGISTER: Once = Once::new();
    // SAFETY: the class outlives all windows; strings are constants.
    unsafe {
        let instance = instance()?;
        REGISTER.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
        });
        CreateWindowExW(
            ex_style,
            CLASS,
            TITLE,
            style,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Receives shortcuts, timers and tray messages. An ordinary top-level window
/// that is never shown, since message-only windows miss system broadcasts.
pub struct HiddenWindow(HWND);

impl HiddenWindow {
    pub fn new() -> Result<Self> {
        let window = create_window(WINDOW_EX_STYLE(0), WINDOW_STYLE(0))?;
        // SAFETY: our own window. Without it, only stopping on lock is lost.
        let _ = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) };
        Ok(Self(window))
    }

    pub fn handle(&self) -> HWND {
        self.0
    }

    pub fn waker(&self) -> Waker {
        Waker(self.0.0 as isize)
    }

    pub fn start_timer(&self, id: usize, interval_ms: u32) {
        // SAFETY: the window belongs to this thread.
        unsafe { SetTimer(Some(self.0), id, interval_ms, None) };
    }

    pub fn stop_timer(&self, id: usize) {
        // SAFETY: as above; fails harmlessly if the timer is not running.
        let _ = unsafe { KillTimer(Some(self.0), id) };
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: created by this thread and destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Lets other threads wake the message loop.
#[derive(Clone, Copy)]
pub struct Waker(isize);

impl Waker {
    pub fn wake(&self) {
        // SAFETY: posting is thread-safe and fails harmlessly once the window is gone.
        let _ =
            unsafe { PostMessageW(Some(HWND(self.0 as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0)) };
    }
}

/// Held for the life of the process, so that only one Voxrilo runs per user.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    /// Returns `None`, after notifying it, if Voxrilo is already running.
    pub fn acquire() -> Result<Option<Self>> {
        // SAFETY: constant strings; the handle is closed on drop.
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\Voxrilo.SingleInstance"))?;
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let guard = Self(mutex);
            if !exists {
                return Ok(Some(guard));
            }
            if let Ok(window) = FindWindowW(CLASS, TITLE) {
                let _ = PostMessageW(Some(window), WM_SECOND_INSTANCE, WPARAM(0), LPARAM(0));
            }
            Ok(None)
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: closes the handle opened above.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Asks a running copy to quit and waits up to five seconds for it.
pub fn quit_running_copy() -> bool {
    for _ in 0..50 {
        // SAFETY: constant strings; posting fails harmlessly if it just quit.
        let running = unsafe {
            FindWindowW(CLASS, TITLE)
                .map(|window| {
                    let _ = PostMessageW(Some(window), WM_QUIT_REQUEST, WPARAM(0), LPARAM(0));
                })
                .is_ok()
        };
        if !running {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

/// `None` to cancel, else whether to delete settings and models too.
pub fn ask_before_uninstall() -> Option<bool> {
    let text = w!(
        "Voxrilo will be removed from this account.\n\nAlso delete its settings and downloaded speech models?"
    );
    // SAFETY: constant strings.
    match unsafe { MessageBoxW(None, text, TITLE, MB_YESNOCANCEL | MB_ICONQUESTION) } {
        IDYES => Some(true),
        IDNO => Some(false),
        _ => None,
    }
}

/// For failures before the overlay and tray exist.
pub fn show_fatal_error(message: &str) {
    let message = wide(message);
    // SAFETY: `message` is NUL-terminated and outlives the call.
    unsafe { MessageBoxW(None, PCWSTR(message.as_ptr()), TITLE, MB_ICONERROR) };
}

/// Opens a file or folder in its default app.
pub fn open_with_shell(path: &Path) {
    let path = wide(&path.to_string_lossy());
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
}
