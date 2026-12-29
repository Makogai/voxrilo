//! Windows integration: shortcut, focused field, text insertion, tray and overlay.
#![cfg(windows)]

mod autostart;
mod canvas;
mod clipboard;
pub mod hotkey;
mod insert;
mod install;
mod menu;
mod motion;
mod overlay;
pub mod panel;
mod shell;
mod sound;
mod target;
mod tray;
pub mod words;

pub use autostart::{autostart_enabled, set_autostart};
pub use canvas::Rect;
pub use clipboard::copy_text;
pub use insert::{InsertError, ask_to_allow_typing, modifiers_down, type_text, typing_allowed};
pub use install::{install, is_installed_copy, uninstall};
pub use menu::{leave_menu, return_to_app, update_menu};
pub use overlay::{Card, CardButton, Overlay, Phase, set_light_theme};
pub use shell::{
    HiddenWindow, SingleInstance, UiEvent, Waker, ask_before_uninstall, open_with_shell,
    prepare_process, quit_running_copy, run_message_loop, show_fatal_error,
};
pub use sound::Sound;
pub use target::{Field, FieldWatcher, Target, is_elevated_above_us};
pub use tray::{MenuItem, Tray};

pub type Error = windows::core::Error;

/// Where settings and models are kept.
pub fn data_folder() -> std::io::Result<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    Ok(std::path::PathBuf::from(base).join("Voxrilo"))
}

/// NUL-terminated UTF-16, as Win32 expects.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
