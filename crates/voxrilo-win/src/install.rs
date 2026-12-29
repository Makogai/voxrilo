//! Installing for the current account: a copy of the program, a Start menu
//! entry and an entry in the list of apps. Needs no administrator rights.

use crate::{
    autostart::{autostart_enabled, set_autostart},
    wide,
};
use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows::Win32::{
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            IPersistFile,
        },
        Registry::{
            HKEY_CURRENT_USER, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RegDeleteTreeW, RegSetKeyValueW,
        },
    },
    UI::Shell::{IShellLinkW, ShellLink},
};
use windows::core::{Interface, PCWSTR, Result, w};

const UNINSTALL_KEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Voxrilo");
/// The licences of the libraries inside. They come with every download.
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn folder(variable: &str, rest: &str) -> io::Result<PathBuf> {
    std::env::var_os(variable)
        .map(|base| PathBuf::from(base).join(rest))
        .ok_or_else(|| io::Error::other(format!("{variable} is not set")))
}

fn program() -> io::Result<PathBuf> {
    folder("LOCALAPPDATA", "Programs\\Voxrilo\\voxrilo.exe")
}

fn start_menu_entry() -> io::Result<PathBuf> {
    folder(
        "APPDATA",
        "Microsoft\\Windows\\Start Menu\\Programs\\Voxrilo.lnk",
    )
}

/// Whether this process is the installed copy.
pub fn is_installed_copy() -> bool {
    matches!((program(), std::env::current_exe()), (Ok(a), Ok(b)) if a == b)
}

/// Returns the installed program. The caller starts it.
pub fn install(version: &str) -> Result<PathBuf> {
    let program = program()?;
    if let Some(folder) = program.parent() {
        fs::create_dir_all(folder)?;
    }
    let this = std::env::current_exe()?;
    let notices = this.with_file_name(NOTICES);
    if notices.exists() {
        fs::copy(notices, program.with_file_name(NOTICES))?;
    }
    fs::copy(this, &program)?;
    create_shortcut(&program, &start_menu_entry()?)?;
    let quoted = format!("\"{}\"", program.display());
    let size = fs::metadata(&program)?.len().div_ceil(1024) as u32;
    for (name, value) in [
        (w!("DisplayName"), "Voxrilo"),
        (w!("DisplayVersion"), version),
        (w!("Publisher"), "Voxrilo"),
        (w!("DisplayIcon"), quoted.as_str()),
        (w!("UninstallString"), &format!("{quoted} --uninstall")),
    ] {
        let value: Vec<u8> = wide(value).into_iter().flat_map(u16::to_le_bytes).collect();
        write_value(name, REG_SZ, &value)?;
    }
    for (name, value) in [
        (w!("NoModify"), 1),
        (w!("NoRepair"), 1),
        (w!("EstimatedSize"), size),
    ] {
        write_value(name, REG_DWORD, &value.to_le_bytes())?;
    }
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
    if let Err(e) = fs::remove_file(start_menu_entry()?)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    // SAFETY: constant string.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, UNINSTALL_KEY) }.ok()?;
    if is_installed_copy() {
        let program = program()?;
        let notices = program.with_file_name(NOTICES);
        if notices.exists() {
            fs::remove_file(notices)?;
        }
        let folder = program.parent().unwrap_or(Path::new(""));
        // A running program cannot delete itself, so this waits two seconds.
        // `rmdir` without /s removes the folder only if nothing else is in it.
        Command::new("cmd")
            .raw_arg(format!(
                "/c ping -n 3 127.0.0.1 >nul & del \"{}\" & rmdir \"{}\"",
                program.display(),
                folder.display()
            ))
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    }
    Ok(())
}

fn write_value(name: PCWSTR, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<()> {
    // SAFETY: `data` is valid for its length.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            UNINSTALL_KEY,
            name,
            kind.0,
            Some(data.as_ptr().cast()),
            data.len() as u32,
        )
    }
    .ok()
}

fn create_shortcut(program: &Path, at: &Path) -> Result<()> {
    let (program, at) = (
        wide(&program.to_string_lossy()),
        wide(&at.to_string_lossy()),
    );
    // SAFETY: COM calls on this thread with NUL-terminated strings.
    unsafe {
        // Fails harmlessly if COM is already running here.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(program.as_ptr()))?;
        link.SetDescription(w!("Dictate into any app"))?;
        link.cast::<IPersistFile>()?.Save(PCWSTR(at.as_ptr()), true)
    }
}
