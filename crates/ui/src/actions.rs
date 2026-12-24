//! Application actions triggered by the interface.

use std::time::Duration;

use unis_app::{LeftoverPreviewSession, NoopUninstallObserver, RestorePlan, RestoreReport};
use unis_core::{
    BackupManifest, BackupSummary, InstalledApp, UninstallMode, UninstallPlan, UninstallResult,
};

const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Operations the interface runs off the UI thread.
pub trait AppActions: Send + Sync + 'static {
    fn plan_uninstall(
        &self,
        app: &InstalledApp,
        mode: UninstallMode,
    ) -> Result<UninstallPlan, String>;

    fn execute_uninstall(&self, plan: &UninstallPlan) -> Result<UninstallResult, String>;

    fn scan_leftovers(&self, app: &InstalledApp) -> Result<LeftoverPreviewSession, String>;

    fn clean_leftovers(&self, session: &LeftoverPreviewSession) -> Result<BackupManifest, String>;

    fn list_backups(&self) -> Result<Vec<BackupSummary>, String>;

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, String>;

    fn restore_backup(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String>;

    fn delete_backup(&self, backup_id: &str) -> Result<(), String>;
}

/// Production actions backed by the Windows platform layer.
pub struct SystemActions;

impl AppActions for SystemActions {
    fn plan_uninstall(
        &self,
        app: &InstalledApp,
        mode: UninstallMode,
    ) -> Result<UninstallPlan, String> {
        unis_app::plan_uninstall(app, mode).map_err(|error| error.to_string())
    }

    fn execute_uninstall(&self, plan: &UninstallPlan) -> Result<UninstallResult, String> {
        let mut observer = NoopUninstallObserver;
        unis_app::execute_uninstall_system(plan, Some(UNINSTALL_TIMEOUT), &mut observer)
            .map_err(|error| error.to_string())
    }

    fn scan_leftovers(&self, app: &InstalledApp) -> Result<LeftoverPreviewSession, String> {
        unis_app::scan_leftovers(app).map_err(|error| error.to_string())
    }

    fn clean_leftovers(&self, session: &LeftoverPreviewSession) -> Result<BackupManifest, String> {
        unis_app::backup_selected_leftovers(session).map_err(|error| error.to_string())
    }

    fn list_backups(&self) -> Result<Vec<BackupSummary>, String> {
        unis_app::list_backups().map_err(|error| error.to_string())
    }

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, String> {
        unis_app::prepare_restore(backup_id).map_err(|error| error.to_string())
    }

    fn restore_backup(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String> {
        unis_app::restore_backup(backup_id, overwrite_existing).map_err(|error| error.to_string())
    }

    fn delete_backup(&self, backup_id: &str) -> Result<(), String> {
        unis_app::delete_backup(backup_id).map_err(|error| error.to_string())
    }
}
