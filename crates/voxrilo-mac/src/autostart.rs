use crate::Result;
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::path::Path;

pub fn autostart_enabled() -> bool {
    // SAFETY: a plain query about our own app.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

/// macOS starts the app itself, so the path does not matter. The user can also
/// see and change this under System Settings, General, Login Items.
pub fn set_autostart(_program: &Path, enabled: bool) -> Result<()> {
    // SAFETY: registers only our own app; errors are returned.
    unsafe {
        let service = SMAppService::mainAppService();
        if enabled {
            service.registerAndReturnError()?;
        } else {
            service.unregisterAndReturnError()?;
        }
    }
    Ok(())
}
