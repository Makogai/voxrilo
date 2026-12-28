//! What this system calls things. Every platform crate has the same constants.

pub const TRAY_HINT: &str =
    "Voxrilo waits in the tray. If you see no icon, start Voxrilo again to open its settings.";
pub const AUTOSTART_NOTE: &str = "Opens quietly in the tray.";
pub const INSTALL_NOTE: &str = "Adds it to your apps, for this account only.";
pub const REMOVE_NOTE: &str =
    "Right-click it in your apps and choose Uninstall, or remove its package.";
pub const ELEVATED: &str = "The system does not allow typing into this app";
pub const SHORTCUT_RULE: &str = "Use Ctrl, Alt or Super with a letter or digit, or a function key";
