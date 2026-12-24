//! Application use cases for persistent interface settings.

use unis_core::UiSettings;
use unis_platform::{FileSettingsStore, SettingsStore as _};

use crate::AppError;

/// Load interface preferences from the roaming application data file.
pub fn load_ui_settings() -> Result<UiSettings, AppError> {
    let store = FileSettingsStore::standard()?;
    Ok(store.load()?)
}

/// Persist interface preferences after clamping invalid column widths.
pub fn save_ui_settings(settings: &UiSettings) -> Result<(), AppError> {
    let store = FileSettingsStore::standard()?;
    store.save(settings)?;
    Ok(())
}

/// Remove the settings file so the next load uses defaults.
pub fn reset_ui_settings() -> Result<(), AppError> {
    let store = FileSettingsStore::standard()?;
    store.reset()?;
    Ok(())
}
