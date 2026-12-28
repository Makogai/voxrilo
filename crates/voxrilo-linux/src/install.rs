//! Installing for the current account: a copy of the program, an entry among
//! the apps and an icon. Needs no administrator rights.

use crate::{
    APP_ID,
    autostart::{autostart_enabled, set_autostart},
    base_folder,
    error::Result,
    portal,
};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(crate) const ICON: &str = include_str!("../assets/voxrilo.svg");

fn program() -> io::Result<PathBuf> {
    let home = std::env::home_dir().ok_or_else(|| io::Error::other("HOME is not set"))?;
    Ok(home.join(".local/bin/voxrilo"))
}

fn app_entry() -> io::Result<PathBuf> {
    let name = format!("applications/{APP_ID}.desktop");
    Ok(base_folder("XDG_DATA_HOME", ".local/share")?.join(name))
}

fn icon() -> io::Result<PathBuf> {
    let name = format!("icons/hicolor/scalable/apps/{APP_ID}.svg");
    Ok(base_folder("XDG_DATA_HOME", ".local/share")?.join(name))
}

/// An AppImage runs from a folder that is gone afterwards, so its file counts.
pub(crate) fn lasting(program: &Path) -> PathBuf {
    match std::env::var_os("APPIMAGE").map(PathBuf::from) {
        Some(image) if image.is_absolute() && is_in_app_image(program) => image,
        _ => program.to_owned(),
    }
}

/// Other programs started from an AppImage get the same variables.
fn is_in_app_image(program: &Path) -> bool {
    std::env::var_os("APPDIR").is_some_and(|folder| program.starts_with(folder))
}

/// Whether this process is an installed copy: ours, or one from a package.
pub fn is_installed_copy() -> bool {
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    current.starts_with("/usr") || program().is_ok_and(|p| p == current)
}

/// Returns the installed program. The caller starts it.
pub fn install(_version: &str) -> Result<PathBuf> {
    let program = program()?;
    // Under another name first: a program that runs cannot be written to.
    let new = program.with_extension("new");
    for file in [&program, &app_entry()?, &icon()?] {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
    }
    // Inside an AppImage too, this is the whole program.
    fs::copy(std::env::current_exe()?, &new)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    fs::rename(&new, &program)?;
    fs::write(icon()?, ICON)?;
    fs::write(app_entry()?, desktop_entry(&program, true))?;
    if autostart_enabled() {
        // The entry names the copy that made it.
        set_autostart(&program, true)?;
    }
    Ok(program)
}

/// Removes everything `install` created. Settings and models are not touched.
pub fn uninstall() -> Result<()> {
    if autostart_enabled() {
        set_autostart(&std::env::current_exe()?, false)?;
    }
    portal::forget_permissions();
    for file in [app_entry()?, icon()?, program()?] {
        match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// The file that makes a program known to desktops.
pub(crate) fn desktop_entry(program: &Path, removable: bool) -> String {
    let program = quoted(&program.to_string_lossy());
    let mut entry = format!(
        "[Desktop Entry]\nType=Application\nName=Voxrilo\nComment=Your voice. Anywhere.\n\
         Exec={program}\nIcon={APP_ID}\nTerminal=false\nCategories=Utility;Accessibility;\n\
         Keywords=dictation;speech;voice;microphone;\nStartupNotify=false\n\
         StartupWMClass=Voxrilo\nActions=toggle;{}\n\n\
         [Desktop Action toggle]\nName=Start or stop dictating\nExec={program} --toggle\n",
        if removable { "uninstall;" } else { "" }
    );
    if removable {
        entry.push_str(&format!(
            "\n[Desktop Action uninstall]\nName=Uninstall\nExec={program} --uninstall\n"
        ));
    }
    entry
}

/// Quoted as the specification of desktop entries asks.
fn quoted(program: &str) -> String {
    let mut out = String::from("\"");
    for c in program.chars() {
        match c {
            // Strings in the file need one backslash more.
            '"' | '`' | '$' => out.push_str("\\\\"),
            '\\' => out.push_str("\\\\\\"),
            '%' => out.push('%'),
            _ => {}
        }
        out.push(c);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_name_the_program_safely() {
        assert_eq!(quoted("/home/a b/voxrilo"), "\"/home/a b/voxrilo\"");
        assert_eq!(quoted("/a$b%c"), "\"/a\\\\$b%%c\"");
        let entry = desktop_entry(Path::new("/x/voxrilo"), true);
        assert!(entry.contains("\nExec=\"/x/voxrilo\"\n"));
        assert!(entry.contains("Exec=\"/x/voxrilo\" --uninstall"));
        assert!(!desktop_entry(Path::new("/x"), false).contains("uninstall"));
    }
}
