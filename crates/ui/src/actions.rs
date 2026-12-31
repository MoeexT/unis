//! Application actions triggered by the interface.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use unis_app::{
    AppError, AuxScanError, BrokenRefScanObserver, BrokenRefScanProgress, CleanupMode,
    CleanupObserver, CleanupOutcome, CleanupProgress, DiagnosticReport, LeftoverPreviewSession,
    LeftoverScanObserver, LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession,
    RestorePlan, RestoreReport, RuntimeAnalysisObserver, RuntimeAnalysisProgress,
    UninstallObserver, WindowPickerCopy,
};
use unis_core::{
    AppEnrichment, BackupSummary, BrokenRefCandidate, BrokenRefCleanupOutcome,
    BrokenRefSweepReport, DiagnosticLogLevel, ExportFormat, ForceRemovalPlan, HighRiskSettings,
    InstalledApp, JobState, LeftoverTarget, OwnerObservation, OwnerWindow, OwnershipLookup,
    RuntimeAdvisory, SlimmingPlan, UiSettings, UninstallMode, UninstallPlan, UninstallReceipt,
    UninstallResult, UpdateCheckResult, UpdateSettings,
};

const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Progress reported while an uninstall job runs off the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UninstallProgress {
    CapturingBaseline,
    State(JobState),
    ProcessStarted { pid: u32 },
}

/// Result of a background scan action, preserving cancellation separately from failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanActionError {
    Cancelled(LeftoverScanPhase),
    Failed(String),
}

impl From<AppError> for ScanActionError {
    fn from(error: AppError) -> Self {
        match error {
            AppError::ScanCancelled { phase } => Self::Cancelled(phase),
            other => Self::Failed(other.to_string()),
        }
    }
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

    fn execute_uninstall_with_timeout(
        &self,
        plan: &UninstallPlan,
        _timeout_secs: u64,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        self.execute_uninstall(plan, cancel, progress)
    }

    fn verify_uninstall(&self, app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt;

    /// Capture the read-only pre-uninstall baseline, returning `None` when it is unavailable.
    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession>;

    fn scan_leftovers(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError>;

    fn scan_uninstalled_leftovers(
        &self,
        target: &str,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError>;

    fn scan_global_leftovers(
        &self,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError>;

    /// Quickly verify only the currently selected items in a cached or stale
    /// review without running a full disk or registry rescan.
    fn verify_selected_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let _ = (cancel, progress);
        Ok(session.clone())
    }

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

    fn restore_backup_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String> {
        let _ = (backup_id, targets, overwrite_existing);
        Err("selected restore is unavailable".to_string())
    }

    fn delete_backup(&self, backup_id: &str) -> Result<(), String>;

    /// List visible top-level windows for ownership lookup.
    fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, String> {
        Err("ownership lookup is unavailable".to_string())
    }

    /// Find the installed app that owns a file or folder.
    fn lookup_owner_path(&self, _path: &str) -> Result<OwnershipLookup, String> {
        Err("ownership lookup is unavailable".to_string())
    }

    /// Find the installed app that owns a window's process.
    fn lookup_owner_window(&self, _window: &OwnerWindow) -> Result<OwnershipLookup, String> {
        Err("ownership lookup is unavailable".to_string())
    }

    /// Launch the interactive screen window picker; returns `Ok(None)` when cancelled.
    fn pick_owner_window(
        &self,
        _cancel: &AtomicBool,
        _copy: WindowPickerCopy,
    ) -> Result<Option<OwnershipLookup>, String> {
        Err("interactive window picker is unavailable".to_string())
    }

    /// Scan all associated items anchored on an observed path, shortcut, or window.
    fn scan_associated_leftovers(
        &self,
        _observation: &OwnerObservation,
        _cancel: &AtomicBool,
        _progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        Err(ScanActionError::Failed(
            "association scan is unavailable".to_string(),
        ))
    }

    /// Highlight a file or folder in Windows Explorer without launching it.
    fn reveal_in_explorer(&self, _path: &Path) -> Result<(), String> {
        Err("File Explorer is unavailable".to_string())
    }

    /// Open Windows Settings at Apps & features to manage Store/MSIX packages.
    fn open_appx_management(&self) -> Result<(), String> {
        Err("Windows Settings is unavailable".to_string())
    }

    /// Return whether this running copy was installed via the Inno Setup installer.
    fn has_installed_uninstaller(&self) -> bool {
        false
    }

    /// Execute self-uninstall: launch the sibling Inno uninstaller for installed builds,
    /// or clean unis-owned per-user data (preserving quarantine backups) for portable builds.
    /// Returns `Ok(true)` if the external uninstaller was launched, `Ok(false)` if portable
    /// data was cleaned in place.
    fn perform_self_uninstall(&self) -> Result<bool, String> {
        Err("self-uninstall is unavailable".to_string())
    }

    /// Open Windows Registry Editor directly at `reg_path`.
    fn open_registry_key(&self, _reg_path: &str) -> Result<(), String> {
        Err("Registry Editor is unavailable".to_string())
    }

    /// Enable or disable adding `unis` to the current user's HKCU `PATH`.
    fn apply_cli_path(&self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }

    /// Enable or disable the per-user Explorer context menu ("Locate with unis").
    fn apply_explorer_context_menu(&self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }

    /// Export installed applications to a file in the default Downloads/sandbox folder.
    fn export_inventory(
        &self,
        _apps: &[InstalledApp],
        _format: ExportFormat,
    ) -> Result<PathBuf, String> {
        Err("inventory export is unavailable".to_string())
    }

    /// Read-only rich metadata enrichment for one app (signature, modify path, broken status, silent hint, footprint).
    fn enrich_app(
        &self,
        app: &InstalledApp,
        _compute_footprint: bool,
        _cancel: &AtomicBool,
    ) -> AppEnrichment {
        AppEnrichment {
            app_id: app.id.clone(),
            ..AppEnrichment::default()
        }
    }

    /// Build a guarded force-removal plan for a broken entry or unlocked system component.
    fn plan_force_removal(
        &self,
        app: &InstalledApp,
        policy: &HighRiskSettings,
    ) -> ForceRemovalPlan {
        unis_app::plan_force_removal(app, policy)
    }

    /// Remove a verified current-user AppX/MSIX package when unlocked in Settings.
    fn remove_appx_package(
        &self,
        _full_name: &str,
        _policy: &HighRiskSettings,
    ) -> Result<UninstallReceipt, String> {
        Err("in-app AppX removal is unavailable".to_string())
    }

    /// Launch an app's Modify/Repair command.
    fn launch_modify(&self, _modify_path: &str) -> Result<(), String> {
        Err("modify command is unavailable".to_string())
    }

    /// Terminate a user-confirmed locking process when unlocked in Settings.
    fn terminate_locking_process(
        &self,
        _pid: u32,
        _start_ticks: u64,
        _policy: &HighRiskSettings,
    ) -> Result<(), String> {
        Err("process termination is unavailable".to_string())
    }

    /// Schedule a locked file for deletion on next Windows reboot.
    fn schedule_delete_on_reboot(&self, _path: &Path) -> Result<(), String> {
        Err("delete-on-reboot is unavailable".to_string())
    }

    /// Update the live diagnostic log level.
    fn update_diagnostic_log_level(&self, _level: DiagnosticLogLevel) {}

    /// Compose a locally scrubbed diagnostic report for inspection/copy/save.
    fn compose_diagnostic_report(
        &self,
        settings: &UiSettings,
        window_summary: &str,
    ) -> DiagnosticReport {
        unis_app::compose_diagnostic_report(settings, window_summary)
    }

    /// Save a composed diagnostic report to disk.
    fn save_diagnostic_report(&self, _report: &DiagnosticReport) -> Result<PathBuf, String> {
        Err("saving diagnostic report is unavailable".to_string())
    }

    /// Check the configured release channel using cryptographic signature verification.
    fn check_for_updates(&self, settings: &UpdateSettings) -> Result<UpdateCheckResult, String> {
        Ok(UpdateCheckResult::UpToDate {
            current_version: unis_core::build_info::VERSION.to_string(),
            channel: settings.channel,
        })
    }

    /// Scan broken references (404 sweeper) read-only while reporting progress.
    fn scan_broken_refs(
        &self,
        _include_firewall: bool,
        _skip_offline_drives: bool,
        _cancel: &AtomicBool,
        _progress: &mut dyn FnMut(BrokenRefScanProgress),
    ) -> Result<BrokenRefSweepReport, AuxScanError> {
        Ok(BrokenRefSweepReport::default())
    }

    /// Remove selected broken references after an optional quarantine backup.
    fn clean_broken_refs(
        &self,
        _candidates: &[BrokenRefCandidate],
        _backup: bool,
    ) -> Result<BrokenRefCleanupOutcome, String> {
        Err("broken-reference cleanup is unavailable".to_string())
    }

    /// Analyze shared runtimes statically on demand while reporting progress.
    fn analyze_shared_runtimes(
        &self,
        _apps: &[InstalledApp],
        _cancel: &AtomicBool,
        _progress: &mut dyn FnMut(RuntimeAnalysisProgress),
    ) -> Result<Vec<RuntimeAdvisory>, AuxScanError> {
        Ok(Vec::new())
    }

    /// Build an in-place cache slimming / config reset plan for an app.
    fn plan_app_slimming(&self, app: &InstalledApp, include_config: bool) -> SlimmingPlan {
        unis_core::build_slimming_plan(&app.id, &app.name, &[], include_config)
    }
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
        self.execute_uninstall_with_timeout(plan, UNINSTALL_TIMEOUT.as_secs(), cancel, progress)
    }

    fn execute_uninstall_with_timeout(
        &self,
        plan: &UninstallPlan,
        timeout_secs: u64,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        let mut observer = ProgressObserver { progress, cancel };
        unis_app::execute_uninstall_system(
            plan,
            Some(Duration::from_secs(timeout_secs)),
            &mut observer,
        )
        .map_err(|error| error.to_string())
    }

    fn verify_uninstall(&self, app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt {
        unis_app::verify_uninstall_system(app, result)
    }

    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
        unis_app::try_capture_leftover_session(app)
    }

    fn scan_leftovers(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let mut observer = ScanProgressObserver { progress, cancel };
        unis_app::scan_leftovers_after_uninstall_observed(app, baseline, &mut observer)
            .map_err(ScanActionError::from)
    }

    fn scan_uninstalled_leftovers(
        &self,
        target: &str,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let mut observer = ScanProgressObserver { progress, cancel };
        unis_app::scan_leftovers_by_target_observed(target, &mut observer)
            .map_err(ScanActionError::from)
    }

    fn scan_global_leftovers(
        &self,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let mut observer = ScanProgressObserver { progress, cancel };
        unis_app::scan_global_leftovers_observed(&mut observer).map_err(ScanActionError::from)
    }

    fn verify_selected_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let mut observer = ScanProgressObserver { progress, cancel };
        unis_app::verify_selected_leftovers_observed(session, &mut observer)
            .map_err(ScanActionError::from)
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

    fn restore_backup_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String> {
        unis_app::restore_backup_selected(backup_id, targets, overwrite_existing)
            .map_err(|error| error.to_string())
    }

    fn delete_backup(&self, backup_id: &str) -> Result<(), String> {
        unis_app::delete_backup(backup_id).map_err(|error| error.to_string())
    }

    fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, String> {
        unis_app::list_owner_windows().map_err(|error| error.to_string())
    }

    fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, String> {
        unis_app::lookup_owner_path(path).map_err(|error| error.to_string())
    }

    fn lookup_owner_window(&self, window: &OwnerWindow) -> Result<OwnershipLookup, String> {
        unis_app::lookup_owner_window(window).map_err(|error| error.to_string())
    }

    fn pick_owner_window(
        &self,
        cancel: &AtomicBool,
        copy: WindowPickerCopy,
    ) -> Result<Option<OwnershipLookup>, String> {
        // Give Windows a brief moment to finish minimizing unis before opening
        // the capture overlay so windows behind unis are cleanly exposed.
        if !cancel.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(120));
        }
        unis_app::pick_owner_window(cancel, copy).map_err(|error| error.to_string())
    }

    fn scan_associated_leftovers(
        &self,
        observation: &OwnerObservation,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let mut observer = ScanProgressObserver { progress, cancel };
        unis_app::scan_leftovers_for_observation_observed(observation, &mut observer)
            .map_err(ScanActionError::from)
    }

    fn reveal_in_explorer(&self, path: &Path) -> Result<(), String> {
        unis_app::reveal_in_explorer(path).map_err(|error| error.to_string())
    }

    fn open_appx_management(&self) -> Result<(), String> {
        unis_app::open_appx_management().map_err(|error| error.to_string())
    }

    fn has_installed_uninstaller(&self) -> bool {
        unis_app::installed_inno_uninstaller().is_some()
    }

    fn perform_self_uninstall(&self) -> Result<bool, String> {
        if let Some(uninstaller) = unis_app::installed_inno_uninstaller() {
            unis_app::launch_inno_uninstaller(&uninstaller)
                .map(|()| true)
                .map_err(|error| error.to_string())
        } else {
            unis_app::clean_self_uninstall_data()
                .map(|_| false)
                .map_err(|error| error.to_string())
        }
    }

    fn open_registry_key(&self, reg_path: &str) -> Result<(), String> {
        unis_app::open_registry_key_in_regedit(reg_path).map_err(|error| error.to_string())
    }

    fn apply_cli_path(&self, enabled: bool) -> Result<(), String> {
        unis_app::set_user_cli_path(enabled)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn apply_explorer_context_menu(&self, enabled: bool) -> Result<(), String> {
        unis_app::set_explorer_context_menu(enabled).map_err(|error| error.to_string())
    }

    fn export_inventory(
        &self,
        apps: &[InstalledApp],
        format: ExportFormat,
    ) -> Result<PathBuf, String> {
        let dest = unis_app::default_export_path(format).map_err(|error| error.to_string())?;
        unis_app::export_apps_to_file(apps, format, &dest).map_err(|error| error.to_string())?;
        Ok(dest)
    }

    fn enrich_app(
        &self,
        app: &InstalledApp,
        compute_footprint: bool,
        cancel: &AtomicBool,
    ) -> AppEnrichment {
        unis_app::enrich_app(app, compute_footprint, cancel)
    }

    fn remove_appx_package(
        &self,
        full_name: &str,
        policy: &HighRiskSettings,
    ) -> Result<UninstallReceipt, String> {
        unis_app::remove_appx_package_verified(full_name, policy).map_err(|error| error.to_string())
    }

    fn launch_modify(&self, modify_path: &str) -> Result<(), String> {
        unis_app::launch_modify_command(modify_path).map_err(|error| error.to_string())
    }

    fn terminate_locking_process(
        &self,
        pid: u32,
        start_ticks: u64,
        policy: &HighRiskSettings,
    ) -> Result<(), String> {
        unis_app::terminate_locking_process_checked(pid, start_ticks, policy)
            .map_err(|error| error.to_string())
    }

    fn schedule_delete_on_reboot(&self, path: &Path) -> Result<(), String> {
        unis_app::schedule_delete_on_reboot_checked(path).map_err(|error| error.to_string())
    }

    fn update_diagnostic_log_level(&self, level: DiagnosticLogLevel) {
        unis_app::update_diagnostic_log_level(level);
    }

    fn save_diagnostic_report(&self, report: &DiagnosticReport) -> Result<PathBuf, String> {
        unis_app::save_diagnostic_report(report).map_err(|error| error.to_string())
    }

    fn check_for_updates(&self, settings: &UpdateSettings) -> Result<UpdateCheckResult, String> {
        unis_app::check_for_updates(settings).map_err(|error| error.to_string())
    }

    fn scan_broken_refs(
        &self,
        include_firewall: bool,
        skip_offline_drives: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(BrokenRefScanProgress),
    ) -> Result<BrokenRefSweepReport, AuxScanError> {
        let mut observer = BrokenRefScanProgressObserver { progress, cancel };
        unis_app::scan_broken_refs_observed(include_firewall, skip_offline_drives, &mut observer)
    }

    fn clean_broken_refs(
        &self,
        candidates: &[BrokenRefCandidate],
        backup: bool,
    ) -> Result<BrokenRefCleanupOutcome, String> {
        unis_app::clean_broken_refs(candidates, backup).map_err(|error| error.to_string())
    }

    fn analyze_shared_runtimes(
        &self,
        apps: &[InstalledApp],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(RuntimeAnalysisProgress),
    ) -> Result<Vec<RuntimeAdvisory>, AuxScanError> {
        let mut observer = RuntimeAnalysisProgressObserver { progress, cancel };
        unis_app::analyze_shared_runtimes_observed(apps, &mut observer)
    }

    fn plan_app_slimming(&self, app: &InstalledApp, include_config: bool) -> SlimmingPlan {
        unis_app::plan_app_slimming(app, include_config)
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

struct ScanProgressObserver<'a> {
    progress: &'a mut dyn FnMut(LeftoverScanProgress),
    cancel: &'a AtomicBool,
}

impl LeftoverScanObserver for ScanProgressObserver<'_> {
    fn progress(&mut self, progress: LeftoverScanProgress) {
        (self.progress)(progress);
    }

    fn should_cancel(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

struct BrokenRefScanProgressObserver<'a> {
    progress: &'a mut dyn FnMut(BrokenRefScanProgress),
    cancel: &'a AtomicBool,
}

impl BrokenRefScanObserver for BrokenRefScanProgressObserver<'_> {
    fn progress(&mut self, progress: BrokenRefScanProgress) {
        (self.progress)(progress);
    }

    fn should_cancel(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

struct RuntimeAnalysisProgressObserver<'a> {
    progress: &'a mut dyn FnMut(RuntimeAnalysisProgress),
    cancel: &'a AtomicBool,
}

impl RuntimeAnalysisObserver for RuntimeAnalysisProgressObserver<'_> {
    fn progress(&mut self, progress: RuntimeAnalysisProgress) {
        (self.progress)(progress);
    }

    fn should_cancel(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}
