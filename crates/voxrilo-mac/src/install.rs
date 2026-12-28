//! Voxrilo is an ordinary app bundle, which the user moves to the Applications
//! folder. There is nothing to install.

use crate::{
    Error, Result,
    autostart::{autostart_enabled, set_autostart},
    main_thread,
};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn};
use objc2_foundation::{NSBundle, NSFileManager, NSString};
use std::path::{Path, PathBuf};

/// Whether this runs from an app bundle, and not from the build folder.
pub fn is_installed_copy() -> bool {
    let path = NSBundle::mainBundle().bundlePath().to_string();
    path.ends_with(".app")
}

/// Never offered in the app bundle.
pub fn install(_version: &str) -> Result<PathBuf> {
    Err(Error::new(
        "Make Voxrilo.app with scripts/package-macos.sh and move it to Applications.",
    ))
}

/// `None` to cancel, else whether to delete settings and models too.
pub fn ask_before_uninstall() -> Option<bool> {
    let alert = NSAlert::new(main_thread());
    alert.setMessageText(&NSString::from_str("Remove Voxrilo?"));
    alert.setInformativeText(&NSString::from_str(
        "Voxrilo moves to the Trash. Also delete its settings and downloaded speech models?",
    ));
    for label in ["Keep Settings", "Delete Everything", "Cancel"] {
        alert.addButtonWithTitle(&NSString::from_str(label));
    }
    let answer = alert.runModal();
    if answer == NSAlertFirstButtonReturn {
        Some(false)
    } else if answer == NSAlertSecondButtonReturn {
        Some(true)
    } else {
        None
    }
}

pub fn uninstall() -> Result<()> {
    if autostart_enabled() {
        set_autostart(Path::new(""), false)?;
    }
    if is_installed_copy() {
        let bundle = NSBundle::mainBundle().bundleURL();
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&bundle, None)?;
    }
    Ok(())
}
