//! macOS integration: shortcut, focused field, text insertion, menu bar and overlay.
#![cfg(target_os = "macos")]

mod autostart;
mod canvas;
mod clipboard;
pub mod hotkey;
mod insert;
mod install;
mod overlay;
pub mod panel;
mod permission;
mod shell;
mod sound;
mod target;
mod tray;
pub mod words;

pub use autostart::{autostart_enabled, set_autostart};
pub use canvas::Rect;
pub use clipboard::copy_text;
pub use insert::{InsertError, modifiers_down, type_text};
pub use install::{ask_before_uninstall, install, is_installed_copy, uninstall};
pub use overlay::{Card, CardButton, Overlay, Phase, set_light_theme};
pub use permission::{ask_to_allow_typing, typing_allowed};
pub use shell::{
    HiddenWindow, SingleInstance, UiEvent, Waker, Window, open_with_shell, prepare_process,
    quit_running_copy, run_message_loop, show_fatal_error,
};
pub use sound::Sound;
pub use target::{Field, FieldWatcher, Target, is_elevated_above_us};
pub use tray::{MenuItem, Tray, leave_menu, return_to_app, update_menu};

use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::NSError;

/// A message from the system, or one of ours.
#[derive(Debug)]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}

impl From<Retained<NSError>> for Error {
    fn from(e: Retained<NSError>) -> Self {
        Self(e.localizedDescription().to_string())
    }
}

/// Where settings and models are kept.
pub fn data_folder() -> std::io::Result<std::path::PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    Ok(std::path::PathBuf::from(home).join("Library/Application Support/Voxrilo"))
}

/// Everything with a window runs on the main thread, as AppKit requires.
fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("the user interface belongs to the main thread")
}
