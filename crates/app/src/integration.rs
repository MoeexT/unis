//! Application-layer wrappers for Windows integrations and inventory exports.

use std::fs;
use std::path::{Path, PathBuf};

use unis_core::{ExportFormat, InstalledApp, export_apps_csv, export_apps_json};

use crate::AppError;

/// Enable or disable adding the running `unis` directory to the current user's `HKCU\Environment\Path`.
pub fn set_user_cli_path(enabled: bool) -> Result<bool, AppError> {
    let exe = std::env::current_exe().map_err(|_| unis_platform::PlatformError::InvalidProgram)?;
    let dir = exe
        .parent()
        .ok_or(unis_platform::PlatformError::InvalidProgram)?;
    Ok(unis_platform::set_user_cli_path(enabled, dir)?)
}

/// Enable or disable the per-user Explorer context menu ("Locate with unis").
pub fn set_explorer_context_menu(enabled: bool) -> Result<(), AppError> {
    let exe = std::env::current_exe().map_err(|_| unis_platform::PlatformError::InvalidProgram)?;
    Ok(unis_platform::set_explorer_context_menu(enabled, &exe)?)
}

/// Open Windows Registry Editor navigated to `reg_path`.
pub fn open_registry_key_in_regedit(reg_path: &str) -> Result<(), AppError> {
    Ok(unis_platform::open_registry_key_in_regedit(reg_path)?)
}

/// Export installed applications to `destination` in the requested format.
pub fn export_apps_to_file(
    apps: &[InstalledApp],
    format: ExportFormat,
    destination: &Path,
) -> Result<(), AppError> {
    let payload = match format {
        ExportFormat::Csv => export_apps_csv(apps),
        ExportFormat::Json => {
            export_apps_json(apps).map_err(|_| unis_platform::PlatformError::Ipc {
                reason: "serialize inventory export",
            })?
        }
    };
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|_| unis_platform::PlatformError::Ipc {
            reason: "create export directory",
        })?;
    }
    fs::write(destination, payload).map_err(|_| unis_platform::PlatformError::Ipc {
        reason: "write inventory export",
    })?;
    Ok(())
}

/// Pick a default timestamped export path under `UNIS_SANDBOX_ROOT/exports` or `%USERPROFILE%\Downloads`.
pub fn default_export_path(format: ExportFormat) -> Result<PathBuf, AppError> {
    let stamp = unis_platform::unix_now();
    let filename = format!("unis-apps-{stamp}.{}", format.extension());
    if let Some(sandbox) = std::env::var_os("UNIS_SANDBOX_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(sandbox).join("exports").join(filename));
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or(unis_platform::PlatformError::SelfUninstallUnavailable)?;
    let downloads = home.join("Downloads");
    let base = if downloads.is_dir() { downloads } else { home };
    Ok(base.join(filename))
}
