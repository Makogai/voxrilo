//! Voxrilo: press a shortcut, speak, and the text appears at the cursor.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The crate for this system. All of them offer the same interface.
#[cfg(target_os = "linux")]
extern crate voxrilo_linux as platform;
#[cfg(target_os = "macos")]
extern crate voxrilo_mac as platform;
#[cfg(windows)]
extern crate voxrilo_win as platform;

mod app;
mod choices;
mod guard;
mod options;
mod pages;
mod recognizer;
mod trace;
mod transcription;

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    let options = match options::Options::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let result = if options.uninstall {
        app::uninstall()
    } else if options.install {
        app::install_and_start()
    } else {
        app::run(options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Release builds have no console to print to.
            platform::show_fatal_error(&format!("Voxrilo stopped because of a problem: {e}"));
            ExitCode::FAILURE
        }
    }
}
