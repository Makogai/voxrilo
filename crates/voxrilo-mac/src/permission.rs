//! Typing into other apps needs the Accessibility permission, which only the
//! user can give, in System Settings.

use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CFType};
use objc2_foundation::{NSString, NSURL};

const SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const CFDictionary) -> u8;
    static kAXTrustedCheckOptionPrompt: &'static CFString;
}

/// Whether the user allowed Voxrilo to type into other apps.
pub fn typing_allowed() -> bool {
    // SAFETY: no preconditions.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Adds Voxrilo to the list in System Settings and opens it there.
pub fn ask_to_allow_typing() {
    // SAFETY: the dictionary holds the documented key and lives during the call.
    unsafe {
        let yes: &CFType = CFBoolean::new(true).as_ref();
        let options = CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[yes]);
        AXIsProcessTrustedWithOptions((&raw const *options).cast());
    }
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(SETTINGS)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}
