//! Linux integration: shortcut, focused field, text insertion, tray and overlay.
//!
//! Windows are drawn here and shown through X11, on Wayland by way of XWayland.
//! What a Wayland desktop does not let apps do by themselves goes through its
//! portals, which ask the user.
#![cfg(target_os = "linux")]

mod accessibility;
mod autostart;
mod canvas;
mod clipboard;
mod desktop;
mod display;
mod error;
pub mod hotkey;
mod insert;
mod install;
mod keys;
mod menu;
mod overlay;
pub mod panel;
mod popup;
mod portal;
mod shell;
mod sound;
mod target;
mod textbox;
mod tray;
pub mod words;

pub use autostart::{autostart_enabled, set_autostart};
pub use canvas::Rect;
pub use clipboard::copy_text;
pub use error::Error;
pub use insert::{InsertError, ask_to_allow_typing, modifiers_down, type_text, typing_allowed};
pub use install::{install, is_installed_copy, uninstall};
pub use menu::{leave_menu, return_to_app, update_menu};
pub use overlay::{Card, CardButton, Overlay, Phase, set_light_theme};
pub use shell::{
    HiddenWindow, SingleInstance, Trouble, UiEvent, Waker, ask_before_uninstall, open_with_shell,
    prepare_process, quit_running_copy, run_message_loop, show_fatal_error, toggle_running_copy,
};
pub use sound::Sound;
pub use target::{Field, FieldWatcher, Target, is_elevated_above_us};
pub use tray::{MenuItem, Tray};

/// The name of the desktop entry, by which desktops know the app.
pub(crate) const APP_ID: &str = "io.github.makogai.Voxrilo";

/// Where settings and models are kept.
pub fn data_folder() -> std::io::Result<std::path::PathBuf> {
    Ok(base_folder("XDG_DATA_HOME", ".local/share")?.join("voxrilo"))
}

/// A folder of the XDG base directory specification.
pub(crate) fn base_folder(variable: &str, default: &str) -> std::io::Result<std::path::PathBuf> {
    if let Some(folder) = std::env::var_os(variable).map(std::path::PathBuf::from)
        && folder.is_absolute()
    {
        return Ok(folder);
    }
    let home = std::env::home_dir().ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    Ok(home.join(default))
}

/// Whether the desktop runs on Wayland, where our windows go through XWayland.
pub(crate) fn on_wayland() -> bool {
    static WAYLAND: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || std::env::var_os("XDG_SESSION_TYPE").is_some_and(|v| v == "wayland")
    });
    *WAYLAND
}
