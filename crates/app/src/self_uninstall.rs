//! Application use cases for uninstalling unis itself.

use std::path::{Path, PathBuf};

use unis_platform::{
    SelfUninstallReport, clean_self_data, default_self_uninstall_targets,
    installed_inno_uninstaller as detect_installed_inno_uninstaller,
    launch_inno_uninstaller as launch_installed_inno_uninstaller,
};

use crate::AppError;

/// Remove unis-owned settings, cache, logs, and IPC files while keeping backups.
pub fn clean_self_uninstall_data() -> Result<SelfUninstallReport, AppError> {
    let targets = default_self_uninstall_targets()?;
    Ok(clean_self_data(&targets)?)
}

/// Locate the Inno uninstaller that belongs to the currently running installed copy.
pub fn installed_inno_uninstaller() -> Option<PathBuf> {
    detect_installed_inno_uninstaller()
}

/// Start the Inno uninstaller without waiting for it to finish.
pub fn launch_inno_uninstaller(program: &Path) -> Result<(), AppError> {
    Ok(launch_installed_inno_uninstaller(program)?)
}
