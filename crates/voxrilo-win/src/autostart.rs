use crate::wide;
use std::path::Path;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{Result, w};

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: windows::core::PCWSTR = w!("Voxrilo");

pub fn autostart_enabled() -> bool {
    // SAFETY: only asks whether the value exists.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

/// Adds or removes the per-user startup entry.
pub fn set_autostart(program: &Path, enabled: bool) -> Result<()> {
    if !enabled {
        // SAFETY: constant, valid strings.
        return unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, NAME) }.ok();
    }

    let command = wide(&format!("\"{}\"", program.display()));
    let size = size_of_val(command.as_slice()) as u32;
    // SAFETY: `command` is valid for `size` bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            NAME,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            size,
        )
    }
    .ok()
}
