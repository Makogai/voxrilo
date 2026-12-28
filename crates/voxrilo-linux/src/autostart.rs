use crate::{APP_ID, base_folder, error::Result, install::desktop_entry};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn entry() -> io::Result<PathBuf> {
    Ok(base_folder("XDG_CONFIG_HOME", ".config")?
        .join("autostart")
        .join(format!("{APP_ID}.desktop")))
}

pub fn autostart_enabled() -> bool {
    // Desktops turn an entry off by marking it.
    entry().and_then(fs::read_to_string).is_ok_and(|text| {
        !text.contains("Hidden=true") && !text.contains("Autostart-enabled=false")
    })
}

/// Adds or removes the per-user startup entry.
pub fn set_autostart(program: &Path, enabled: bool) -> Result<()> {
    let entry = entry()?;
    if !enabled {
        fs::remove_file(entry)?;
        return Ok(());
    }
    if let Some(folder) = entry.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(
        entry,
        desktop_entry(&crate::install::lasting(program), false),
    )?;
    Ok(())
}
