//! AppX/MSIX inventory use cases and the Windows Settings handoff.

use crate::AppError;

/// Open Windows Settings at Apps & features to manage Store and MSIX packages.
pub fn open_appx_management() -> Result<(), AppError> {
    unis_platform::open_apps_and_features_settings()?;
    Ok(())
}
