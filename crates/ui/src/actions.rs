//! Application actions triggered by the interface.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use unis_app::{
    CleanupMode, CleanupObserver, CleanupOutcome, CleanupProgress, LeftoverPreviewSession,
    LeftoverSnapshotSession, RestorePlan, RestoreReport, UninstallObserver,
};
use unis_core::{
    BackupSummary, InstalledApp, JobState, UninstallMode, UninstallPlan, UninstallResult,
};

const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Progress reported while an uninstall job runs off the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallProgress {
    CapturingBaseline,
    State(JobState),
    ProcessStarted { pid: u32 },
}

/// Operations the interface runs off the UI thread.
pub trait AppActions: Send + Sync + 'static {
    fn plan_uninstall(
        &self,
        app: &InstalledApp,
        mode: UninstallMode,
    ) -> Result<UninstallPlan, String>;

    fn execute_uninstall(
        &self,
        plan: &UninstallPlan,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(UninstallProgress),
    ) -> Result<UninstallResult, String>;

    /// Capture the read-only pre-uninstall baseline, returning `None` when it is unavailable.
    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession>;

    fn scan_leftovers(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
    ) -> Result<LeftoverPreviewSession, String>;

    fn scan_uninstalled_leftovers(&self, target: &str) -> Result<LeftoverPreviewSession, String>;

    fn scan_global_leftovers(&self) -> Result<LeftoverPreviewSession, String>;

    fn clean_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        mode: CleanupMode,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(CleanupProgress),
    ) -> Result<CleanupOutcome, String>;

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

    fn execute_uninstall(
        &self,
        plan: &UninstallPlan,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        let mut observer = ProgressObserver { progress, cancel };
        unis_app::execute_uninstall_system(plan, Some(UNINSTALL_TIMEOUT), &mut observer)
            .map_err(|error| error.to_string())
    }

    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
        unis_app::try_capture_leftover_session(app)
    }

    fn scan_leftovers(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
    ) -> Result<LeftoverPreviewSession, String> {
        unis_app::scan_leftovers_after_uninstall(app, baseline).map_err(|error| error.to_string())
    }

    fn scan_uninstalled_leftovers(&self, target: &str) -> Result<LeftoverPreviewSession, String> {
        unis_app::scan_leftovers_by_target(target).map_err(|error| error.to_string())
    }

    fn scan_global_leftovers(&self) -> Result<LeftoverPreviewSession, String> {
        unis_app::scan_global_leftovers().map_err(|error| error.to_string())
    }

    fn clean_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        mode: CleanupMode,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(CleanupProgress),
    ) -> Result<CleanupOutcome, String> {
        let mut observer = CleanupProgressObserver { progress, cancel };
        match mode {
            CleanupMode::Backup => {
                unis_app::backup_selected_leftovers_observed(session, &mut observer)
            }
            CleanupMode::Permanent => {
                unis_app::delete_selected_leftovers_observed(session, &mut observer)
            }
        }
        .map_err(|error| error.to_string())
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

struct ProgressObserver<'a> {
    progress: &'a mut dyn FnMut(UninstallProgress),
    cancel: &'a AtomicBool,
}

impl UninstallObserver for ProgressObserver<'_> {
    fn state_changed(&mut self, state: JobState) {
        (self.progress)(UninstallProgress::State(state));
    }

    fn process_started(&mut self, pid: u32) {
        (self.progress)(UninstallProgress::ProcessStarted { pid });
    }

    fn should_stop_waiting(&mut self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

struct CleanupProgressObserver<'a> {
    progress: &'a mut dyn FnMut(CleanupProgress),
    cancel: &'a AtomicBool,
}

impl CleanupObserver for CleanupProgressObserver<'_> {
    fn progress(&mut self, progress: CleanupProgress) {
        (self.progress)(progress);
    }

    fn should_cancel(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}
