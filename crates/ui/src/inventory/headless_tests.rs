use super::ReviewFreshness;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, Theme, TitleBar, table::TableDelegate as _};
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
    MouseButton, NavigationDirection, ParentElement as _, Pixels, ScrollDelta, ScrollEvent,
    Styled as _, TestAppContext, TextAlign, VisualTestContext, point, px, rems, size,
};
use parking_lot::Mutex;
use unis_app::{
    AppIcon, AuxScanError, BrokenRefScanPhase, BrokenRefScanProgress, CleanupCancellation,
    CleanupMode, CleanupOutcome, CleanupPhase, CleanupProgress, LeftoverPreviewSession,
    LeftoverScanPhase, LeftoverScanProgress, LeftoverSnapshotSession, RestorePlan, RestorePlanItem,
    RestoreReport, RuntimeAnalysisProgress,
};
use unis_core::{
    AccentPreference, AccentPreset, AppLanguage, AppSource, AppearanceSettings, BackupEntry,
    BackupManifest, BackupPayload, BackupSummary, BasePalettePreference, BrokenRefCandidate,
    BrokenRefCleanupOutcome, BrokenRefKind, BrokenRefSweepReport, ClassifiedLeftover, ColorHex,
    ColumnWidths, EffectiveMotion, EffectiveWindowMaterial, ExitOutcome, HistoryKind, InstallScope,
    InstalledApp, LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport, LeftoverSource,
    LeftoverTarget, MaterialCapabilities, MaterialUnavailableReason, MotionPreference,
    OccupancyState, OccupancyUnknownReason, OccupierKind, OccupyingProcess, OperationHistory,
    OwnerMatch, OwnerObservation, OwnerWindow, OwnershipEvidence, OwnershipLookup, PathFacts,
    PlannedUninstallCommand, RegistryHive, RegistryKeyRef, RegistryView, RemovalState,
    ResolvedTheme, RuntimeAdvisory, RuntimeAdvisoryStatus, RuntimeFamily, SemanticCategory,
    SlimmingCandidate, SlimmingPlan, SurfacePattern, SystemAppearance, SystemHighContrastColors,
    SystemTheme, TargetOccupancy, ThemePreference, UiSettings, UninstallMode, UninstallPlan,
    UninstallReceipt, UninstallResult, UninstallSnapshot, UninstallVerification, VolumeDisposition,
    WindowMaterialPreference, mica_unavailable_reason,
};

use crate::actions::{AppActions, ScanActionError, UninstallProgress};
use crate::theme::{self, metrics};

use super::{
    AppCategory, AppSortKey, AppTable, AppearanceSource, CancelEffect, CleanupState,
    HistoryBackend, HistoryRefresh, IconSource, InventorySource, InventoryView, LeftoverRescan,
    Locale, Modal, NoopIconSource, NoticeTone, ScanRetry, SettingsBackend, SortDirection,
    TaskOutcome, TaskOutcomeAction, TaskStage, bind_keys, cleanup_cancelled_message,
    texture_from_icon,
};

struct FakeSource {
    results: Mutex<VecDeque<Result<Vec<InstalledApp>, String>>>,
}

impl FakeSource {
    fn ok(apps: Vec<InstalledApp>) -> Self {
        Self {
            results: Mutex::new(VecDeque::from([Ok(apps)])),
        }
    }

    fn sequence(results: impl IntoIterator<Item = Result<Vec<InstalledApp>, String>>) -> Self {
        Self {
            results: Mutex::new(results.into_iter().collect()),
        }
    }
}

impl InventorySource for FakeSource {
    fn load(&self) -> Result<Vec<InstalledApp>, String> {
        self.results
            .lock()
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))
    }
}

struct FakeActionState {
    calls: Vec<String>,
    plan_error: Option<String>,
    baseline_available: bool,
    execute: Result<UninstallResult, String>,
    verification: UninstallVerification,
    scan: Result<LeftoverPreviewSession, ScanActionError>,
    scan_queue: VecDeque<Result<LeftoverPreviewSession, ScanActionError>>,
    verify_queue: VecDeque<Result<LeftoverPreviewSession, ScanActionError>>,
    cleaned: Vec<Vec<LeftoverTarget>>,
    clean: Result<CleanupOutcome, String>,
    backups: Result<Vec<BackupSummary>, String>,
    restore_plan: Result<RestorePlan, String>,
    restore: Result<RestoreReport, String>,
    restore_selected_calls: Vec<(String, Vec<String>, bool)>,
    delete: Result<(), String>,
    owner_windows: Result<Vec<OwnerWindow>, String>,
    owner_path: Option<Result<OwnershipLookup, String>>,
    owner_window: Option<Result<OwnershipLookup, String>>,
    pick_window: Option<Result<Option<OwnershipLookup>, String>>,
    reveal_result: Result<(), String>,
    open_appx_management: Result<(), String>,
    has_installed_uninstaller: bool,
    self_uninstall_result: Result<bool, String>,
    broken_ref_cleanups: Vec<(Vec<String>, bool)>,
    slim_plan: Option<SlimmingPlan>,
}

struct FakeActions {
    state: Mutex<FakeActionState>,
}

impl FakeActions {
    fn new() -> Self {
        let manifest = cleanup_manifest();
        Self {
            state: Mutex::new(FakeActionState {
                calls: Vec::new(),
                plan_error: None,
                baseline_available: true,
                execute: Ok(uninstall_result(ExitOutcome::Success, Some(0))),
                verification: UninstallVerification {
                    state: RemovalState::ConfirmedRemoved,
                    registration_present: Some(false),
                    installation_present: Some(false),
                },
                scan: Ok(leftover_session()),
                scan_queue: VecDeque::new(),
                verify_queue: VecDeque::new(),
                cleaned: Vec::new(),
                clean: Ok(CleanupOutcome::Completed {
                    manifest: manifest.clone(),
                    skipped_targets: 0,
                    blocked_targets: Vec::new(),
                }),
                backups: Ok(vec![
                    backup_summary("1700000000-contoso", Some("Contoso Editor"), 2, 4096),
                    backup_summary("1700000100-fabrikam", None, 1, 512),
                ]),
                restore_plan: Ok(RestorePlan {
                    manifest: manifest.clone(),
                    items: vec![RestorePlanItem {
                        target: LeftoverTarget::FileSystem(PathBuf::from(
                            r"C:\Program Files\Contoso",
                        )),
                        exists: false,
                    }],
                }),
                restore: Ok(RestoreReport {
                    backup_id: manifest.id.clone(),
                    restored_count: 1,
                    overwritten_count: 0,
                }),
                restore_selected_calls: Vec::new(),
                delete: Ok(()),
                owner_windows: Ok(Vec::new()),
                owner_path: None,
                owner_window: None,
                pick_window: None,
                reveal_result: Ok(()),
                open_appx_management: Ok(()),
                has_installed_uninstaller: false,
                self_uninstall_result: Ok(false),
                broken_ref_cleanups: Vec::new(),
                slim_plan: None,
            }),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.state.lock().calls.clone()
    }

    fn set_plan_error(&self, error: &str) {
        self.state.lock().plan_error = Some(error.to_string());
    }

    fn set_baseline_available(&self, available: bool) {
        self.state.lock().baseline_available = available;
    }

    fn set_execute_result(&self, result: Result<UninstallResult, String>) {
        self.state.lock().execute = result;
    }

    fn set_verification(&self, verification: UninstallVerification) {
        self.state.lock().verification = verification;
    }

    fn set_scan_result(&self, result: Result<LeftoverPreviewSession, String>) {
        self.state.lock().scan = result.map_err(ScanActionError::Failed);
    }

    fn push_scan_result(&self, result: Result<LeftoverPreviewSession, String>) {
        self.state
            .lock()
            .scan_queue
            .push_back(result.map_err(ScanActionError::Failed));
    }

    fn set_scan_action_result(&self, result: Result<LeftoverPreviewSession, ScanActionError>) {
        self.state.lock().scan = result;
    }

    fn push_scan_action_result(&self, result: Result<LeftoverPreviewSession, ScanActionError>) {
        self.state.lock().scan_queue.push_back(result);
    }

    fn push_verify_result(&self, result: Result<LeftoverPreviewSession, String>) {
        self.state
            .lock()
            .verify_queue
            .push_back(result.map_err(ScanActionError::Failed));
    }

    fn push_verify_action_result(&self, result: Result<LeftoverPreviewSession, ScanActionError>) {
        self.state.lock().verify_queue.push_back(result);
    }

    fn cleaned_targets(&self) -> Vec<Vec<LeftoverTarget>> {
        self.state.lock().cleaned.clone()
    }

    fn set_clean_result(&self, result: Result<BackupManifest, String>) {
        self.state.lock().clean = result.map(|manifest| CleanupOutcome::Completed {
            manifest,
            skipped_targets: 0,
            blocked_targets: Vec::new(),
        });
    }

    fn set_clean_outcome(&self, result: Result<CleanupOutcome, String>) {
        self.state.lock().clean = result;
    }

    fn set_slim_plan(&self, plan: SlimmingPlan) {
        self.state.lock().slim_plan = Some(plan);
    }

    fn set_backups_result(&self, result: Result<Vec<BackupSummary>, String>) {
        self.state.lock().backups = result;
    }

    fn set_restore_plan_result(&self, result: Result<RestorePlan, String>) {
        self.state.lock().restore_plan = result;
    }

    fn set_restore_result(&self, result: Result<RestoreReport, String>) {
        self.state.lock().restore = result;
    }

    fn restore_selected_calls(&self) -> Vec<(String, Vec<String>, bool)> {
        self.state.lock().restore_selected_calls.clone()
    }

    fn set_delete_result(&self, result: Result<(), String>) {
        self.state.lock().delete = result;
    }

    fn set_owner_windows(&self, result: Result<Vec<OwnerWindow>, String>) {
        self.state.lock().owner_windows = result;
    }

    fn set_owner_path_lookup(&self, result: Result<OwnershipLookup, String>) {
        self.state.lock().owner_path = Some(result);
    }

    fn set_owner_window_lookup(&self, result: Result<OwnershipLookup, String>) {
        self.state.lock().owner_window = Some(result);
    }

    fn set_pick_window_result(&self, result: Result<Option<OwnershipLookup>, String>) {
        self.state.lock().pick_window = Some(result);
    }

    fn set_reveal_result(&self, result: Result<(), String>) {
        self.state.lock().reveal_result = result;
    }

    fn set_open_appx_management(&self, result: Result<(), String>) {
        self.state.lock().open_appx_management = result;
    }

    fn broken_ref_cleanups(&self) -> Vec<(Vec<String>, bool)> {
        self.state.lock().broken_ref_cleanups.clone()
    }
}

impl AppActions for FakeActions {
    fn plan_uninstall(
        &self,
        app: &InstalledApp,
        mode: UninstallMode,
    ) -> Result<UninstallPlan, String> {
        let mut state = self.state.lock();
        state.calls.push(format!("plan:{}:{mode:?}", app.id));
        if let Some(error) = &state.plan_error {
            return Err(error.clone());
        }
        Ok(UninstallPlan {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            mode,
            command: PlannedUninstallCommand::Exe {
                program: r"C:\Program Files\Contoso\uninstall.exe".to_string(),
                args: if mode == UninstallMode::Silent {
                    vec!["/S".to_string()]
                } else {
                    Vec::new()
                },
            },
            requires_elevation: true,
        })
    }

    fn execute_uninstall(
        &self,
        plan: &UninstallPlan,
        _cancel: &AtomicBool,
        progress: &mut dyn FnMut(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        let mut state = self.state.lock();
        state.calls.push(format!("execute:{}", plan.app_id));
        let result = state.execute.clone();
        drop(state);
        progress(UninstallProgress::State(unis_core::JobState::Preparing));
        progress(UninstallProgress::State(unis_core::JobState::Elevating));
        progress(UninstallProgress::ProcessStarted { pid: 4242 });
        progress(UninstallProgress::State(unis_core::JobState::WaitingExit));
        match &result {
            Ok(outcome) => progress(UninstallProgress::State(match outcome.outcome {
                ExitOutcome::Success | ExitOutcome::SuccessRebootRequired => {
                    unis_core::JobState::Succeeded
                }
                ExitOutcome::UserCancelled | ExitOutcome::WaitCancelled => {
                    unis_core::JobState::Cancelled
                }
                ExitOutcome::Failed | ExitOutcome::TimedOut => unis_core::JobState::Failed,
            })),
            Err(_) => progress(UninstallProgress::State(unis_core::JobState::Failed)),
        }
        result
    }

    fn verify_uninstall(&self, app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt {
        let mut state = self.state.lock();
        state.calls.push(format!("verify:{}", app.id));
        let mut receipt = UninstallReceipt::after_vendor(app, result, None, None);
        receipt.verification = state.verification.clone();
        receipt
    }

    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
        let mut state = self.state.lock();
        state.calls.push(format!("baseline:{}", app.id));
        state.baseline_available.then(|| LeftoverSnapshotSession {
            locations: unis_core::SystemLocations::default(),
            plan: unis_core::SnapshotPlan::default(),
            snapshot: UninstallSnapshot::default(),
        })
    }

    fn scan_leftovers(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let result = {
            let mut state = self.state.lock();
            state.calls.push(format!(
                "scan:{}:{}",
                app.id,
                if baseline.is_some() {
                    "baseline"
                } else {
                    "standalone"
                }
            ));
            state
                .scan_queue
                .pop_front()
                .unwrap_or_else(|| state.scan.clone())
        };
        report_fake_scan_progress(cancel, progress)?;
        result
    }

    fn scan_uninstalled_leftovers(
        &self,
        target: &str,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let result = {
            let mut state = self.state.lock();
            state.calls.push(format!("scan_target:{target}"));
            state
                .scan_queue
                .pop_front()
                .unwrap_or_else(|| state.scan.clone())
        };
        report_fake_scan_progress(cancel, progress)?;
        result
    }

    fn scan_global_leftovers(
        &self,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let result = {
            let mut state = self.state.lock();
            state.calls.push("scan_global".to_string());
            state
                .scan_queue
                .pop_front()
                .unwrap_or_else(|| state.scan.clone())
        };
        report_fake_scan_progress(cancel, progress)?;
        result
    }

    fn verify_selected_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let result = {
            let mut state = self.state.lock();
            state.calls.push("verify_selected".to_string());
            state
                .verify_queue
                .pop_front()
                .unwrap_or_else(|| Ok(session.clone()))
        };
        report_fake_scan_progress(cancel, progress)?;
        result
    }

    fn clean_leftovers(
        &self,
        session: &LeftoverPreviewSession,
        mode: CleanupMode,
        _cancel: &AtomicBool,
        progress: &mut dyn FnMut(CleanupProgress),
    ) -> Result<CleanupOutcome, String> {
        let mut state = self.state.lock();
        state.cleaned.push(session.selected_targets());
        state.calls.push(match mode {
            CleanupMode::Backup => "clean".to_string(),
            CleanupMode::Permanent => "clean_permanent".to_string(),
        });
        let result = state.clean.clone();
        drop(state);
        progress(CleanupProgress {
            phase: CleanupPhase::CheckingOccupancy,
            completed_targets: 0,
            total_targets: session.summary().selected_count,
        });
        if mode == CleanupMode::Permanent {
            progress(CleanupProgress {
                phase: CleanupPhase::Deleting,
                completed_targets: 0,
                total_targets: session.summary().selected_count,
            });
        }
        result
    }

    fn list_backups(&self) -> Result<Vec<BackupSummary>, String> {
        let mut state = self.state.lock();
        state.calls.push("list_backups".to_string());
        state.backups.clone()
    }

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, String> {
        let mut state = self.state.lock();
        state.calls.push(format!("prepare_restore:{backup_id}"));
        state.restore_plan.clone()
    }

    fn restore_backup(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String> {
        let mut state = self.state.lock();
        state
            .calls
            .push(format!("restore:{backup_id}:{overwrite_existing}"));
        state.restore.clone()
    }

    fn restore_backup_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, String> {
        let mut state = self.state.lock();
        state.restore_selected_calls.push((
            backup_id.to_string(),
            targets.iter().map(crate::leftover::target_label).collect(),
            overwrite_existing,
        ));
        state
            .calls
            .push(format!("restore_selected:{backup_id}:{overwrite_existing}"));
        let mut report = state.restore.clone()?;
        if report.backup_id == backup_id {
            report.restored_count = targets.len();
        }
        Ok(report)
    }

    fn delete_backup(&self, backup_id: &str) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push(format!("delete:{backup_id}"));
        state.delete.clone()
    }

    fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, String> {
        let mut state = self.state.lock();
        state.calls.push("owner_windows".to_string());
        state.owner_windows.clone()
    }

    fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, String> {
        let mut state = self.state.lock();
        state.calls.push(format!("owner_path:{path}"));
        match &state.owner_path {
            Some(result) => result.clone(),
            None => Ok(OwnershipLookup {
                observation: OwnerObservation::path(path, false),
                matches: Vec::new(),
                orphan_name: None,
                system_host: false,
            }),
        }
    }

    fn lookup_owner_window(&self, window: &OwnerWindow) -> Result<OwnershipLookup, String> {
        let mut state = self.state.lock();
        state
            .calls
            .push(format!("owner_window:{}", window.process_id));
        match &state.owner_window {
            Some(result) => result.clone(),
            None => Ok(OwnershipLookup {
                observation: OwnerObservation::from_window(window),
                matches: Vec::new(),
                orphan_name: None,
                system_host: false,
            }),
        }
    }

    fn pick_owner_window(
        &self,
        _cancel: &AtomicBool,
        _copy: unis_app::WindowPickerCopy,
    ) -> Result<Option<OwnershipLookup>, String> {
        let mut state = self.state.lock();
        state.calls.push("pick_owner_window".to_string());
        match &state.pick_window {
            Some(result) => result.clone(),
            None => Ok(None),
        }
    }

    fn scan_associated_leftovers(
        &self,
        observation: &OwnerObservation,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(LeftoverScanProgress),
    ) -> Result<LeftoverPreviewSession, ScanActionError> {
        let label = observation
            .primary_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "window".to_string());
        let result = {
            let mut state = self.state.lock();
            state.calls.push(format!("scan_associated:{label}"));
            state
                .scan_queue
                .pop_front()
                .unwrap_or_else(|| state.scan.clone())
        };
        report_fake_scan_progress(cancel, progress)?;
        result
    }

    fn reveal_in_explorer(&self, path: &std::path::Path) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push(format!("reveal:{}", path.display()));
        state.reveal_result.clone()
    }

    fn open_appx_management(&self) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push("open_appx_management".to_string());
        state.open_appx_management.clone()
    }

    fn has_installed_uninstaller(&self) -> bool {
        self.state.lock().has_installed_uninstaller
    }

    fn perform_self_uninstall(&self) -> Result<bool, String> {
        let mut state = self.state.lock();
        state.calls.push("self_uninstall".to_string());
        state.self_uninstall_result.clone()
    }

    fn open_registry_key(&self, reg_path: &str) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push(format!("open_regedit:{reg_path}"));
        Ok(())
    }

    fn apply_cli_path(&self, enabled: bool) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push(format!("cli_path:{enabled}"));
        Ok(())
    }

    fn apply_explorer_context_menu(&self, enabled: bool) -> Result<(), String> {
        let mut state = self.state.lock();
        state.calls.push(format!("explorer_menu:{enabled}"));
        Ok(())
    }

    fn export_inventory(
        &self,
        apps: &[InstalledApp],
        format: unis_core::ExportFormat,
    ) -> Result<PathBuf, String> {
        let mut state = self.state.lock();
        state
            .calls
            .push(format!("export:{}:{}", format.extension(), apps.len()));
        Ok(PathBuf::from(format!(
            r"C:\Users\Contoso\Downloads\unis-apps.{}",
            format.extension()
        )))
    }

    fn remove_appx_package(
        &self,
        full_name: &str,
        policy: &unis_core::HighRiskSettings,
    ) -> Result<UninstallReceipt, String> {
        let mut state = self.state.lock();
        state.calls.push(format!("remove_appx:{full_name}"));
        if !policy.allow_appx_removal {
            return Err("permission denied: allow_appx_removal is off".to_string());
        }
        Ok(UninstallReceipt {
            app_id: format!("appx:{full_name}"),
            app_name: "Contoso Store".to_string(),
            install_location: None,
            outcome: ExitOutcome::Success,
            exit_code: Some(0),
            elevated: false,
            process_left_running: false,
            verification: UninstallVerification {
                state: RemovalState::ConfirmedRemoved,
                registration_present: Some(false),
                installation_present: None,
            },
            cleanup: unis_core::CleanupReceipt::default(),
            irreversible_changes: vec![unis_core::IrreversibleChange::VendorUninstaller],
        })
    }

    fn scan_broken_refs(
        &self,
        include_firewall: bool,
        skip_offline_drives: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(BrokenRefScanProgress),
    ) -> Result<BrokenRefSweepReport, AuxScanError> {
        let mut state = self.state.lock();
        state.calls.push(format!(
            "scan_broken_refs:{include_firewall}:{skip_offline_drives}"
        ));
        drop(state);
        let phase_count = if include_firewall { 5 } else { 4 };
        progress(BrokenRefScanProgress {
            phase: BrokenRefScanPhase::UserPath,
            phase_index: 0,
            phase_count,
            entries_checked: 3,
            candidates_found: 0,
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(AuxScanError::Cancelled);
        }
        progress(BrokenRefScanProgress {
            phase: BrokenRefScanPhase::Verifying,
            phase_index: phase_count - 1,
            phase_count,
            entries_checked: 12,
            candidates_found: 2,
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(AuxScanError::Cancelled);
        }
        Ok(fake_broken_ref_report())
    }

    fn clean_broken_refs(
        &self,
        candidates: &[BrokenRefCandidate],
        backup: bool,
    ) -> Result<BrokenRefCleanupOutcome, String> {
        let mut state = self.state.lock();
        state.broken_ref_cleanups.push((
            candidates
                .iter()
                .map(|candidate| candidate.id.clone())
                .collect(),
            backup,
        ));
        state
            .calls
            .push(format!("clean_broken_refs:{}:{}", candidates.len(), backup));
        Ok(BrokenRefCleanupOutcome {
            removed: candidates.len(),
            skipped: 0,
            backup_id: backup.then(|| "1700000300-broken-refs".to_string()),
        })
    }

    fn analyze_shared_runtimes(
        &self,
        apps: &[InstalledApp],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(RuntimeAnalysisProgress),
    ) -> Result<Vec<RuntimeAdvisory>, AuxScanError> {
        let mut state = self.state.lock();
        state
            .calls
            .push(format!("analyze_shared_runtimes:{}", apps.len()));
        drop(state);
        let total = apps.len();
        progress(RuntimeAnalysisProgress {
            completed: 0,
            total,
            current_app: apps.first().map(|app| app.name.clone()),
            files_scanned: 0,
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(AuxScanError::Cancelled);
        }
        progress(RuntimeAnalysisProgress {
            completed: total,
            total,
            current_app: None,
            files_scanned: 48,
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(AuxScanError::Cancelled);
        }
        Ok(fake_runtime_advisories())
    }

    fn plan_app_slimming(&self, app: &InstalledApp, include_config: bool) -> SlimmingPlan {
        let mut state = self.state.lock();
        state.calls.push("plan_slim".to_string());
        state.slim_plan.clone().unwrap_or_else(|| {
            unis_core::build_slimming_plan(&app.id, &app.name, &[], include_config)
        })
    }
}

fn report_fake_scan_progress(
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(LeftoverScanProgress),
) -> Result<(), ScanActionError> {
    progress(LeftoverScanProgress {
        phase: LeftoverScanPhase::Discovering,
        phase_index: 0,
        phase_count: 4,
        completed_units: 1,
        total_units: 3,
        entries_examined: 0,
        candidates_found: 0,
        current_location: Some(
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall".to_string(),
        ),
    });
    if cancel.load(Ordering::SeqCst) {
        return Err(ScanActionError::Cancelled(LeftoverScanPhase::Discovering));
    }
    progress(LeftoverScanProgress {
        phase: LeftoverScanPhase::ScanningFiles,
        phase_index: 2,
        phase_count: 4,
        completed_units: 1,
        total_units: 2,
        entries_examined: 48,
        candidates_found: 2,
        current_location: Some(r"C:\Program Files\Contoso".to_string()),
    });
    if cancel.load(Ordering::SeqCst) {
        return Err(ScanActionError::Cancelled(LeftoverScanPhase::ScanningFiles));
    }
    Ok(())
}

fn uninstall_result(outcome: ExitOutcome, exit_code: Option<u32>) -> UninstallResult {
    UninstallResult {
        app_id: "contoso".to_string(),
        app_name: "Contoso Editor".to_string(),
        mode: UninstallMode::Silent,
        outcome,
        exit_code,
        elevated: true,
        process_left_running: false,
    }
}

fn backup_summary(
    id: &str,
    app_name: Option<&str>,
    entry_count: usize,
    total_size_bytes: u64,
) -> BackupSummary {
    BackupSummary {
        id: id.to_string(),
        created_at: 1_700_000_000,
        app_name: app_name.map(str::to_string),
        entry_count,
        total_size_bytes,
    }
}

fn cleanup_manifest() -> BackupManifest {
    let mut manifest = BackupManifest::new("1700000000-contoso", 1_700_000_000);
    manifest.app_id = Some("contoso".to_string());
    manifest.app_name = Some("Contoso Editor".to_string());
    manifest.entries.push(BackupEntry {
        target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
        captured_at: 1_700_000_000,
        payload: BackupPayload::File {
            stored_path: "files/0001".to_string(),
            size_bytes: 2 * 1024 * 1024,
            sha256: unis_core::sha256_hex(b"contoso"),
            modified_unix: None,
        },
    });
    manifest
}

fn leftover_report() -> LeftoverReport {
    fn item(
        target: LeftoverTarget,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
        classification: LeftoverClass,
        reason: LeftoverReason,
        size: Option<u64>,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership,
                path_facts: Some(PathFacts::default()),
            },
            classification,
            reason,
            observed_size_bytes: size,
        }
    }
    LeftoverReport {
        app_id: "contoso".to_string(),
        app_name: "Contoso Editor".to_string(),
        items: vec![
            item(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
                LeftoverSource::InstallLocation,
                OwnershipEvidence::RegisteredInstallLocation,
                LeftoverClass::SafeToClean,
                LeftoverReason::RegisteredInstallLocation,
                Some(2 * 1024 * 1024),
            ),
            item(
                LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
                )),
                LeftoverSource::UninstallRegistryKey,
                OwnershipEvidence::RegisteredUninstallEntry,
                LeftoverClass::SafeToClean,
                LeftoverReason::RegisteredUninstallKey,
                None,
            ),
            item(
                LeftoverTarget::FileSystem(PathBuf::from(
                    r"C:\Users\Contoso\AppData\Local\Contoso",
                )),
                LeftoverSource::ApplicationData,
                OwnershipEvidence::NameMatch,
                LeftoverClass::NeedsReview,
                LeftoverReason::NameMatchRequiresReview,
                Some(4096),
            ),
            item(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso\link")),
                LeftoverSource::InstallLocation,
                OwnershipEvidence::RegisteredInstallLocation,
                LeftoverClass::Protected,
                LeftoverReason::ReparsePoint,
                Some(1024),
            ),
        ],
        diff: None,
    }
}

fn leftover_session() -> LeftoverPreviewSession {
    LeftoverPreviewSession::from_report(&leftover_report())
}

fn leftover_session_filtered(keep: impl Fn(&LeftoverTarget) -> bool) -> LeftoverPreviewSession {
    let mut report = leftover_report();
    report.items.retain(|item| keep(&item.candidate.target));
    LeftoverPreviewSession::from_report(&report)
}

fn global_leftover_report() -> LeftoverReport {
    fn review(
        target: LeftoverTarget,
        source: LeftoverSource,
        size: Option<u64>,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership: OwnershipEvidence::NameMatch,
                path_facts: Some(PathFacts::default()),
            },
            classification: LeftoverClass::NeedsReview,
            reason: LeftoverReason::NameMatchRequiresReview,
            observed_size_bytes: size,
        }
    }
    LeftoverReport {
        app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
        app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
        items: vec![
            review(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\OldApp")),
                LeftoverSource::InstallLocation,
                Some(3 * 1024 * 1024),
            ),
            review(
                LeftoverTarget::FileSystem(PathBuf::from(r"C:\Users\Contoso\AppData\Local\OldApp")),
                LeftoverSource::ApplicationData,
                Some(4096),
            ),
        ],
        diff: None,
    }
}

fn global_leftover_session() -> LeftoverPreviewSession {
    LeftoverPreviewSession::from_report(&global_leftover_report())
}

fn global_leftover_session_filtered(
    keep: impl Fn(&LeftoverTarget) -> bool,
) -> LeftoverPreviewSession {
    let mut report = global_leftover_report();
    report.items.retain(|item| keep(&item.candidate.target));
    LeftoverPreviewSession::from_report(&report)
}

fn app(id: &str, name: &str) -> InstalledApp {
    InstalledApp {
        id: id.to_string(),
        name: name.to_string(),
        version: None,
        publisher: None,
        install_location: None,
        display_icon: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: None,
        source: AppSource::Registry {
            hive: RegistryHive::LocalMachine,
            view: RegistryView::Registry64,
            key: id.to_string(),
        },
        install_scope: InstallScope::Machine,
        system_component: false,
        is_update: false,
    }
}

fn fixture_apps() -> Vec<InstalledApp> {
    let mut contoso = app("contoso", "Contoso Editor");
    contoso.version = Some("2.4.1".to_string());
    contoso.publisher = Some("Contoso Labs".to_string());
    contoso.install_location = Some(PathBuf::from(r"C:\Program Files\Contoso"));
    contoso.uninstall_string = Some(r"C:\Program Files\Contoso\uninstall.exe".to_string());
    contoso.quiet_uninstall_string = Some(r"C:\Program Files\Contoso\uninstall.exe /S".to_string());
    contoso.estimated_size_kb = Some(20_480);
    contoso.install_date = Some("20260102".to_string());

    let mut fabrikam = app("fabrikam", "Fabrikam Viewer");
    fabrikam.publisher = Some("Fabrikam".to_string());
    fabrikam.version = Some("1.0".to_string());
    fabrikam.install_scope = InstallScope::CurrentUser;
    fabrikam.estimated_size_kb = Some(512);

    let mut system = app("system", "Windows System Component");
    system.system_component = true;
    let mut update = app("update", "Security Update KB123456");
    update.is_update = true;

    vec![contoso, fabrikam, system, update]
}

fn fake_broken_ref_report() -> BrokenRefSweepReport {
    let broken = |id: &str,
                  kind: BrokenRefKind,
                  source_location: &str,
                  raw_value: &str,
                  target_path: &str| BrokenRefCandidate {
        id: id.to_string(),
        kind,
        source_location: source_location.to_string(),
        raw_value: raw_value.to_string(),
        target_path: target_path.to_string(),
        volume: VolumeDisposition::FixedLocal,
        actionable: true,
        note: String::new(),
    };
    BrokenRefSweepReport {
        scanned_count: 12,
        broken: vec![
            broken(
                "path:3",
                BrokenRefKind::UserPathEntry,
                r"HKCU\Environment\Path",
                r"C:\Tools\Gone",
                r"C:\Tools\Gone",
            ),
            broken(
                "shell:contoso",
                BrokenRefKind::ShellContextVerb,
                r"HKCU\Software\Classes\*\shell\Contoso\command",
                r#""C:\Program Files\Contoso\gone.exe" "%1""#,
                r"C:\Program Files\Contoso\gone.exe",
            ),
        ],
        skipped_offline_or_removable: vec![BrokenRefCandidate {
            id: "path:usb".to_string(),
            kind: BrokenRefKind::UserPathEntry,
            source_location: r"HKCU\Environment\Path".to_string(),
            raw_value: r"E:\PortableTools".to_string(),
            target_path: r"E:\PortableTools".to_string(),
            volume: VolumeDisposition::RemovableOrOffline,
            actionable: false,
            note: String::new(),
        }],
    }
}

fn fake_runtime_advisories() -> Vec<RuntimeAdvisory> {
    vec![
        RuntimeAdvisory {
            app_id: "contoso".to_string(),
            runtime_name: "Microsoft Visual C++ 2015-2022 Redistributable (x64)".to_string(),
            family: RuntimeFamily::VcRedist2015To2022,
            status: RuntimeAdvisoryStatus::ReferencedByApps,
            referencing_apps: vec!["Contoso Editor".to_string(), "Fabrikam Viewer".to_string()],
            shared_dll_ref_count: None,
            auto_selected: false,
            note: String::new(),
        },
        RuntimeAdvisory {
            app_id: "missing-runtime".to_string(),
            runtime_name: "Microsoft Visual C++ 2013 Redistributable (x64)".to_string(),
            family: RuntimeFamily::VcRedist2013,
            status: RuntimeAdvisoryStatus::NoStaticReferenceFound,
            referencing_apps: Vec::new(),
            shared_dll_ref_count: None,
            auto_selected: false,
            note: String::new(),
        },
    ]
}

fn open_view(
    cx: &mut TestAppContext,
    source: FakeSource,
    locale: Locale,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_sources(
            window,
            cx,
            Arc::new(source),
            Arc::new(NoopIconSource),
            locale,
        )
    })
}

fn open_view_with_actions(
    cx: &mut TestAppContext,
    source: FakeSource,
    actions: Arc<FakeActions>,
    locale: Locale,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_actions(
            window,
            cx,
            Arc::new(source),
            Arc::new(NoopIconSource),
            actions,
            locale,
        )
    })
}

struct MemorySettingsState {
    load: Result<UiSettings, String>,
    saves: Vec<UiSettings>,
    resets: usize,
    save_error: Option<String>,
}

struct MemorySettingsBackend {
    state: Mutex<MemorySettingsState>,
}

impl MemorySettingsBackend {
    fn with_settings(settings: UiSettings) -> Self {
        Self {
            state: Mutex::new(MemorySettingsState {
                load: Ok(settings),
                saves: Vec::new(),
                resets: 0,
                save_error: None,
            }),
        }
    }

    fn default() -> Self {
        Self::with_settings(UiSettings::default())
    }

    fn failing_load(error: &str) -> Self {
        Self {
            state: Mutex::new(MemorySettingsState {
                load: Err(error.to_string()),
                saves: Vec::new(),
                resets: 0,
                save_error: None,
            }),
        }
    }

    fn set_save_error(&self, error: Option<&str>) {
        self.state.lock().save_error = error.map(str::to_string);
    }

    fn last_saved(&self) -> Option<UiSettings> {
        self.state.lock().saves.last().cloned()
    }

    fn saved(&self) -> Vec<UiSettings> {
        self.state.lock().saves.clone()
    }

    fn resets(&self) -> usize {
        self.state.lock().resets
    }
}

impl SettingsBackend for MemorySettingsBackend {
    fn load(&self) -> Result<UiSettings, String> {
        self.state.lock().load.clone()
    }

    fn save(&self, settings: &UiSettings) -> Result<(), String> {
        let mut state = self.state.lock();
        if let Some(error) = &state.save_error {
            return Err(error.clone());
        }
        state.saves.push(settings.clone().normalized());
        Ok(())
    }

    fn reset(&self) -> Result<(), String> {
        self.state.lock().resets += 1;
        Ok(())
    }
}

struct MemoryHistoryState {
    load: Result<HistoryRefresh, String>,
    record_error: Option<String>,
    recorded: Vec<HistoryKind>,
}

struct MemoryHistoryBackend {
    state: Mutex<MemoryHistoryState>,
}

impl MemoryHistoryBackend {
    fn new(refresh: HistoryRefresh) -> Self {
        Self {
            state: Mutex::new(MemoryHistoryState {
                load: Ok(refresh),
                record_error: None,
                recorded: Vec::new(),
            }),
        }
    }

    fn empty() -> Self {
        Self::new(HistoryRefresh {
            history: OperationHistory::default(),
            utc_offset_seconds: 8 * 3_600,
            rechecked: 0,
        })
    }

    fn failing_load(error: &str) -> Self {
        Self {
            state: Mutex::new(MemoryHistoryState {
                load: Err(error.to_string()),
                record_error: None,
                recorded: Vec::new(),
            }),
        }
    }

    fn recorded(&self) -> Vec<HistoryKind> {
        self.state.lock().recorded.clone()
    }
}

impl HistoryBackend for MemoryHistoryBackend {
    fn load(&self) -> Result<HistoryRefresh, String> {
        self.state.lock().load.clone()
    }

    fn record(&self, kind: HistoryKind) -> Result<HistoryRefresh, String> {
        let mut state = self.state.lock();
        if let Some(error) = &state.record_error {
            return Err(error.clone());
        }
        state.recorded.push(kind.clone());
        let mut refreshed = state.load.clone().unwrap_or(HistoryRefresh {
            history: OperationHistory::default(),
            utc_offset_seconds: 0,
            rechecked: 0,
        });
        let timestamp = refreshed
            .history
            .entries
            .iter()
            .map(|entry| entry.timestamp)
            .max()
            .unwrap_or(1_700_000_000)
            + 1;
        refreshed.history.push(timestamp, kind);
        state.load = Ok(refreshed.clone());
        Ok(refreshed)
    }
}

fn open_view_with_history(
    cx: &mut TestAppContext,
    source: FakeSource,
    actions: Arc<FakeActions>,
    locale: Locale,
    history: Arc<MemoryHistoryBackend>,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_history(
            window,
            cx,
            Arc::new(source),
            Arc::new(NoopIconSource),
            actions,
            locale,
            history,
        )
    })
}

fn open_view_with_settings(
    cx: &mut TestAppContext,
    source: FakeSource,
    actions: Arc<FakeActions>,
    locale: Locale,
    settings: Arc<MemorySettingsBackend>,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_settings(
            window,
            cx,
            Arc::new(source),
            Arc::new(NoopIconSource),
            actions,
            locale,
            settings,
        )
    })
}

#[derive(Clone)]
struct SharedAppearanceSource {
    state: Arc<Mutex<SystemAppearance>>,
}

impl SharedAppearanceSource {
    fn new(appearance: SystemAppearance) -> Self {
        Self {
            state: Arc::new(Mutex::new(appearance)),
        }
    }

    fn set(&self, appearance: SystemAppearance) {
        *self.state.lock() = appearance;
    }
}

impl AppearanceSource for SharedAppearanceSource {
    fn snapshot(&self) -> SystemAppearance {
        *self.state.lock()
    }
}

fn supported_mica_system() -> SystemAppearance {
    SystemAppearance {
        theme: SystemTheme::Light,
        accent: ColorHex::from_rgb(0x00, 0x67, 0xC0),
        transparency_enabled: true,
        animations_enabled: true,
        high_contrast: None,
        materials: MaterialCapabilities {
            acrylic_unavailable: None,
            mica_unavailable: None,
            mica_alt_unavailable: None,
        },
    }
}

fn open_view_with_appearance(
    cx: &mut TestAppContext,
    source: FakeSource,
    actions: Arc<FakeActions>,
    locale: Locale,
    settings: Arc<MemorySettingsBackend>,
    appearance: SharedAppearanceSource,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_settings_and_appearance(
            window,
            cx,
            Arc::new(source),
            Arc::new(NoopIconSource),
            actions,
            locale,
            settings,
            Arc::new(appearance),
        )
    })
}

fn tall_settings_window(cx: &mut gpui_kit::VisualTestContext) {
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(1000.), px(2000.)));
    cx.update(|window, cx| window.render_frame(cx));
}

fn open_settings_panel(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

fn pump_appearance(cx: &mut gpui_kit::VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

struct CaptureFrame {
    content: gpui_kit::Entity<InventoryView>,
    width: Pixels,
    height: Pixels,
}

impl gpui_kit::Render for CaptureFrame {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
            .w(self.width)
            .h(self.height)
            .child(self.content.clone())
    }
}

struct CaptureKeepAlive;

impl gpui_kit::Render for CaptureKeepAlive {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::div().size_full()
    }
}

#[test]
#[ignore = "renders real GPUI windows and writes fictional-data screenshots"]
fn render_appearance_screenshots() {
    let output = PathBuf::from(
        std::env::var("UNIS_SCREENSHOT_DIR")
            .expect("set UNIS_SCREENSHOT_DIR to the screenshot output directory"),
    );
    let outcome = Arc::new(Mutex::new(None));
    let outcome_for_app = outcome.clone();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            gpui_kit::open_window(
                gpui_kit::WindowOptions {
                    window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                        origin: Default::default(),
                        size: size(px(1.), px(1.)),
                    })),
                    show: false,
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| CaptureKeepAlive),
            )
            .detach();
            cx.spawn(async move |cx| {
                let result = render_all_appearance_screenshots(cx, &output).await;
                *outcome_for_app.lock() = Some(result);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

    outcome
        .lock()
        .take()
        .expect("capture task should finish")
        .expect("appearance screenshots should render");
}

struct CaptureWindow {
    handle: gpui_kit::AnyWindowHandle,
    appearance: SharedAppearanceSource,
    content: gpui_kit::Entity<InventoryView>,
    platform_scale: f32,
}

const CAPTURE_WIDTH: f32 = 1100.;
const CAPTURE_HEIGHT: f32 = 720.;

async fn render_all_appearance_screenshots(
    cx: &mut gpui_kit::AsyncApp,
    output: &std::path::Path,
) -> Result<(), String> {
    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    open_settings(cx, &window).await?;
    scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-zh-light-windows11-mica.png"),
        1.0,
    )?;
    scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-zh-light-settings-motion.png"),
        1.0,
    )?;
    scroll_control_to_top(cx, &window, "settings-base-neutral", 110.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-zh-light-base-tone-previews.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-theme-dark").await?;
    click_capture(cx, &window, "settings-base-warm").await?;
    click_capture(cx, &window, "settings-accent-violet").await?;
    scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-zh-dark-warm-violet.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-reset-appearance").await?;
    scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;

    window.appearance.set(SystemAppearance {
        theme: SystemTheme::Light,
        accent: ColorHex::from_rgb(0x00, 0x67, 0xC0),
        transparency_enabled: true,
        animations_enabled: false,
        high_contrast: None,
        materials: MaterialCapabilities {
            acrylic_unavailable: None,
            mica_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
            mica_alt_unavailable: Some(MaterialUnavailableReason::UnsupportedWindowsVersion),
        },
    });
    wait(cx, 350).await;
    scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-windows10-solid-fallback-zh-light.png"),
        1.0,
    )?;

    window.appearance.set(supported_mica_system());
    wait(cx, 350).await;
    save_capture(
        cx,
        &window,
        output.join("appearance-windows11-real-mica-zh-light.png"),
        1.0,
    )?;

    window.appearance.set(SystemAppearance {
        high_contrast: Some(SystemHighContrastColors::default()),
        ..supported_mica_system()
    });
    wait(cx, 350).await;
    scroll_settings(cx, &window, -5_000.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-high-contrast-override-zh.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-motion-reduced").await?;
    scroll_control_to_top(cx, &window, "settings-material-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-high-contrast-motion-adjusted-zh.png"),
        1.0,
    )?;

    window.appearance.set(SystemAppearance {
        animations_enabled: false,
        ..supported_mica_system()
    });
    wait(cx, 350).await;
    click_capture(cx, &window, "settings-motion-system").await?;
    scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-follow-windows-animation-off-zh-light.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await?;

    let custom_settings = UiSettings {
        language: Some(AppLanguage::En),
        theme: ThemePreference::Dark,
        base_palette: BasePalettePreference::Custom(ColorHex::from_rgb(0x8A, 0x6A, 0x3D)),
        accent: AccentPreference::Custom(ColorHex::from_rgb(0xFF, 0xF8, 0x00)),
        motion: MotionPreference::Full,
        ..UiSettings::default()
    };
    let window =
        open_capture_window(cx, Locale::En, custom_settings, supported_mica_system()).await?;
    set_capture_scale(cx, &window, 1.0).await?;
    open_settings(cx, &window).await?;
    scroll_control_to_top(cx, &window, "settings-accent-system", 64.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-en-dark-custom-colors.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-motion-reduced").await?;
    scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-motion-reduced-en-dark.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-motion-off").await?;
    scroll_control_to_top(cx, &window, "settings-motion-system", 100.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-motion-off-en-dark.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await?;

    let reset_settings = UiSettings {
        language: Some(AppLanguage::En),
        theme: ThemePreference::Dark,
        base_palette: BasePalettePreference::Warm,
        accent: AccentPreference::Preset(AccentPreset::Violet),
        motion: MotionPreference::Off,
        include_system_and_updates: true,
        column_widths: ColumnWidths::from_array([340, 220, 120, 100, 130]),
        ..UiSettings::default()
    };
    let window =
        open_capture_window(cx, Locale::En, reset_settings, supported_mica_system()).await?;
    set_capture_scale(cx, &window, 1.0).await?;
    open_settings(cx, &window).await?;
    click_capture(cx, &window, "settings-reset-appearance").await?;
    scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-reset-preserves-other-settings-en.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await?;

    for (scale, name) in [
        (1.0, "appearance-en-100.png"),
        (1.25, "appearance-en-125.png"),
        (1.5, "appearance-en-150.png"),
        (2.0, "appearance-en-200.png"),
    ] {
        let settings = UiSettings {
            language: Some(AppLanguage::En),
            motion: MotionPreference::Full,
            ..UiSettings::default()
        };
        let window = open_capture_window(cx, Locale::En, settings, supported_mica_system()).await?;
        set_capture_scale(cx, &window, scale).await?;
        open_settings(cx, &window).await?;
        scroll_control_to_top(cx, &window, "settings-theme-system", 104.).await?;
        save_capture(cx, &window, output.join(name), scale)?;
        close_capture_window(cx, window).await?;
    }

    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-inventory-zh-light.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await?;

    let inventory_settings = UiSettings {
        language: Some(AppLanguage::En),
        theme: ThemePreference::Dark,
        base_palette: BasePalettePreference::Warm,
        accent: AccentPreference::Preset(AccentPreset::Violet),
        motion: MotionPreference::Reduced,
        include_system_and_updates: true,
        ..UiSettings::default()
    };
    let window =
        open_capture_window(cx, Locale::En, inventory_settings, supported_mica_system()).await?;
    set_capture_scale(cx, &window, 1.0).await?;
    save_capture(
        cx,
        &window,
        output.join("appearance-inventory-en-dark.png"),
        1.0,
    )?;
    cx.update_window(window.handle, |_, window, cx| {
        window.click("nav-system-components", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening system components for capture: {error}"))?;
    wait(cx, 260).await;
    save_capture(
        cx,
        &window,
        output.join("appearance-inventory-en-dark-system-components.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await?;

    capture_cleanup_screens(cx, output).await?;
    capture_history_screen(cx, output).await?;
    capture_settings_categories(cx, output).await?;
    capture_about_screen(cx, output).await
}

fn capture_row_sizes(count: usize, height: f32) -> std::rc::Rc<Vec<gpui_kit::Size<Pixels>>> {
    std::rc::Rc::new(
        (0..count)
            .map(|_| size(px(0.), px(height)))
            .collect::<Vec<_>>(),
    )
}

async fn capture_settings_categories(
    cx: &mut gpui_kit::AsyncApp,
    output: &std::path::Path,
) -> Result<(), String> {
    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    cx.update_window(window.handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening settings categories for capture: {error}"))?;
    wait(cx, 240).await;
    for (category, name) in [
        ("settings-cat-general", "settings-general-zh-light.png"),
        ("settings-cat-uninstall", "settings-uninstall-zh-light.png"),
        ("settings-cat-safety", "settings-safety-zh-light.png"),
        (
            "settings-cat-diagnostics",
            "settings-diagnostics-zh-light.png",
        ),
    ] {
        click_capture(cx, &window, category).await?;
        wait(cx, 200).await;
        scroll_settings(cx, &window, -5_000.).await?;
        save_capture(cx, &window, output.join(name), 1.0)?;
    }
    close_capture_window(cx, window).await
}

async fn capture_cleanup_screens(
    cx: &mut gpui_kit::AsyncApp,
    output: &std::path::Path,
) -> Result<(), String> {
    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    cx.update_window(window.handle, |_, window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening cleanup for capture: {error}"))?;
    wait(cx, 280).await;
    save_capture(
        cx,
        &window,
        output.join("cleanup-leftovers-zh-light.png"),
        1.0,
    )?;

    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        let preview = cx.new(|_| {
            crate::leftover::LeftoverPreviewView::from_session(leftover_session(), Locale::ZhCn)
                .embedded()
        });
        content.update(cx, |view, cx| {
            view.cleanup_section = crate::cleanup_page::CleanupSection::Leftovers;
            view.cleanup_motion = None;
            view.cleanup_leftover_review = Some(super::CleanupLeftoverReview {
                view: preview,
                app_name: "Contoso Editor".to_string(),
                reboot_required: false,
                rescan: LeftoverRescan::Target("Contoso Editor".to_string()),
                freshness: ReviewFreshness::Fresh,
                cleanup: CleanupState::Idle,
            });
            cx.notify();
        });
        window.render_frame(cx);
    })
    .map_err(|error| format!("seeding leftover review capture: {error}"))?;
    wait(cx, 160).await;
    save_capture(
        cx,
        &window,
        output.join("cleanup-leftovers-results-zh-light.png"),
        1.0,
    )?;

    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        content.update(cx, |view, cx| {
            let report = fake_broken_ref_report();
            view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
            view.cleanup_motion = None;
            view.cleanup_broken_skipped_row_sizes =
                capture_row_sizes(report.skipped_offline_or_removable.len(), 96.);
            view.broken_ref_selection.clear();
            view.broken_ref_selection
                .insert("shell:contoso".to_string());
            view.sweep_report = Some(std::rc::Rc::new(report));
            view.rebuild_broken_ref_list();
            view.sweep_report_options = Some((false, true));
            cx.notify();
        });
        window.render_frame(cx);
    })
    .map_err(|error| format!("seeding broken-reference capture: {error}"))?;
    wait(cx, 160).await;
    save_capture(
        cx,
        &window,
        output.join("cleanup-broken-refs-zh-light.png"),
        1.0,
    )?;

    cx.update_window(window.handle, |_, window, cx| {
        window.click("cleanup-broken-delete-0", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening broken-reference confirm for capture: {error}"))?;
    wait(cx, 160).await;
    save_capture(
        cx,
        &window,
        output.join("cleanup-broken-refs-confirm-zh-light.png"),
        1.0,
    )?;
    cx.update_window(window.handle, |_, window, cx| {
        window.click("broken-ref-cleanup-cancel", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("closing broken-reference confirm for capture: {error}"))?;
    wait(cx, 120).await;

    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        content.update(cx, |view, cx| {
            let advisories = fake_runtime_advisories();
            view.cleanup_section = crate::cleanup_page::CleanupSection::Runtimes;
            view.cleanup_motion = None;
            view.runtime_advisories = Some(std::rc::Rc::new(advisories));
            view.rebuild_runtime_list();
            cx.notify();
        });
        window.render_frame(cx);
    })
    .map_err(|error| format!("seeding runtime capture: {error}"))?;
    wait(cx, 160).await;
    save_capture(
        cx,
        &window,
        output.join("cleanup-runtimes-zh-light.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await
}

async fn capture_history_screen(
    cx: &mut gpui_kit::AsyncApp,
    output: &std::path::Path,
) -> Result<(), String> {
    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        content.update(cx, |view, cx| {
            let mut history = OperationHistory::default();
            history.push(
                1_700_000_100,
                HistoryKind::Cleanup {
                    app_name: Some("Contoso Editor".to_string()),
                    backup_id: Some("1700000000-contoso".to_string()),
                    quarantined_targets: 3,
                    permanently_deleted_targets: 0,
                    skipped_targets: 1,
                    cancelled: false,
                    rolled_back: false,
                },
            );
            history.push(
                1_700_000_200,
                HistoryKind::Uninstall {
                    app_id: "fabrikam".to_string(),
                    app_name: "Fabrikam Viewer".to_string(),
                    receipt: None,
                    error: Some("The uninstaller could not be started.".to_string()),
                    rechecked_at: None,
                },
            );
            history.push(
                1_700_000_300,
                HistoryKind::Restore {
                    backup_id: "1700000000-contoso".to_string(),
                    restored_targets: 2,
                    overwritten_targets: 0,
                    selected: false,
                },
            );
            history.push(1_700_000_400, history_reboot_pending_kind(1_700_000_400));
            view.history.history = history;
            view.history.utc_offset_seconds = 8 * 3_600;
            view.history.loaded = true;
            view.history.loading = false;
            view.history.error = None;
            view.history.save_error = None;
            cx.notify();
        });
        window.click("nav-history", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening history for capture: {error}"))?;
    wait(cx, 280).await;
    save_capture(
        cx,
        &window,
        output.join("history-timeline-zh-light.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await
}

async fn capture_about_screen(
    cx: &mut gpui_kit::AsyncApp,
    output: &std::path::Path,
) -> Result<(), String> {
    let window = open_capture_window(
        cx,
        Locale::ZhCn,
        UiSettings::default(),
        supported_mica_system(),
    )
    .await?;
    set_capture_scale(cx, &window, 1.0).await?;
    open_settings(cx, &window).await?;
    cx.update_window(window.handle, |_, window, cx| {
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening about for capture: {error}"))?;
    wait(cx, 280).await;
    save_capture(cx, &window, output.join("settings-about-zh-light.png"), 1.0)?;
    click_capture(cx, &window, "settings-about-whats-new").await?;
    wait(cx, 220).await;
    save_capture(
        cx,
        &window,
        output.join("settings-about-expanded-zh-light.png"),
        1.0,
    )?;
    click_capture(cx, &window, "settings-about-whats-new").await?;
    wait(cx, 160).await;
    click_capture(cx, &window, "settings-about-licenses").await?;
    wait(cx, 220).await;
    save_capture(
        cx,
        &window,
        output.join("settings-about-licenses-zh-light.png"),
        1.0,
    )?;
    close_capture_window(cx, window).await
}

async fn open_capture_window(
    cx: &mut gpui_kit::AsyncApp,
    locale: Locale,
    settings: UiSettings,
    system: SystemAppearance,
) -> Result<CaptureWindow, String> {
    let backend = Arc::new(MemorySettingsBackend::with_settings(settings));
    let appearance = SharedAppearanceSource::new(system);
    let content_appearance = appearance.clone();
    let content_slot: Arc<parking_lot::Mutex<Option<gpui_kit::Entity<InventoryView>>>> =
        Arc::new(parking_lot::Mutex::new(None));
    let content_slot_for_build = content_slot.clone();
    let options = gpui_kit::WindowOptions {
        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
            origin: Default::default(),
            size: size(px(CAPTURE_WIDTH), px(CAPTURE_HEIGHT)),
        })),
        show: false,
        ..TitleBar::window_options()
    };
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("unis");
            Theme::sync_system_appearance(Some(window), cx);
            let content = cx.new(|cx| {
                InventoryView::new_with_settings_and_appearance(
                    window,
                    cx,
                    Arc::new(FakeSource::ok(fixture_apps())),
                    Arc::new(NoopIconSource),
                    Arc::new(FakeActions::new()),
                    locale,
                    backend,
                    Arc::new(content_appearance),
                )
            });
            content.update(cx, |view, _| {
                view.capture_viewport = Some(size(px(CAPTURE_WIDTH), px(CAPTURE_HEIGHT)));
            });
            content_slot_for_build.lock().replace(content.clone());
            cx.new(|_| CaptureFrame {
                content,
                width: px(CAPTURE_WIDTH),
                height: px(CAPTURE_HEIGHT),
            })
        })
    });
    let (handle, _) = opening
        .await
        .map_err(|error| format!("opening capture window: {error}"))?;
    wait(cx, 450).await;
    let platform_scale = cx
        .update_window(handle, |_, window, _| window.scale_factor())
        .map_err(|error| format!("reading capture scale: {error}"))?;
    let content = content_slot
        .lock()
        .take()
        .expect("capture content is created with the window");
    Ok(CaptureWindow {
        handle,
        appearance,
        content,
        platform_scale,
    })
}

async fn close_capture_window(
    cx: &mut gpui_kit::AsyncApp,
    window: CaptureWindow,
) -> Result<(), String> {
    cx.update_window(window.handle, |_, window, _| window.remove_window())
        .map_err(|error| format!("closing capture window: {error}"))?;
    wait(cx, 180).await;
    Ok(())
}

async fn set_capture_scale(
    cx: &mut gpui_kit::AsyncApp,
    window: &CaptureWindow,
    scale: f32,
) -> Result<(), String> {
    let logical_width = (CAPTURE_WIDTH * scale / window.platform_scale).max(CAPTURE_WIDTH);
    let logical_height = (CAPTURE_HEIGHT * scale / window.platform_scale).max(CAPTURE_HEIGHT);
    cx.update_window(window.handle, |_, window, _| {
        window.resize(size(px(logical_width), px(logical_height)));
        window.refresh();
    })
    .map_err(|error| format!("resizing capture window: {error}"))?;
    for _ in 0..80 {
        wait(cx, 25).await;
        let settled = cx
            .update_window(window.handle, |_, window, _| {
                let viewport = window.viewport_size();
                (f32::from(viewport.width) - logical_width).abs() <= 1.5
                    && (f32::from(viewport.height) - logical_height).abs() <= 1.5
            })
            .map_err(|error| format!("measuring capture window: {error}"))?;
        if settled {
            break;
        }
    }
    cx.update_window(window.handle, |_, window, cx| {
        window.set_scale_factor(scale);
        window.refresh();
        window.render_frame(cx);
    })
    .map_err(|error| format!("scaling capture window: {error}"))?;
    wait(cx, 80).await;
    Ok(())
}

async fn open_settings(cx: &mut gpui_kit::AsyncApp, window: &CaptureWindow) -> Result<(), String> {
    cx.update_window(window.handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("opening settings: {error}"))?;
    wait(cx, 280).await;
    Ok(())
}

async fn scroll_settings(
    cx: &mut gpui_kit::AsyncApp,
    window: &CaptureWindow,
    downwards: f32,
) -> Result<(), String> {
    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        window.render_frame(cx);
        let current = content.read(cx).settings_scroll.offset().y;
        set_capture_settings_offset(&content, window, cx, current - px(downwards));
        window.render_frame(cx);
    })
    .map_err(|error| format!("scrolling settings: {error}"))?;
    wait(cx, 80).await;
    Ok(())
}

async fn scroll_control_to_top(
    cx: &mut gpui_kit::AsyncApp,
    window: &CaptureWindow,
    id: &'static str,
    gap_above: f32,
) -> Result<(), String> {
    scroll_settings(cx, window, -5_000.).await?;
    let content = window.content.clone();
    cx.update_window(window.handle, move |_, window, cx| {
        window.render_frame(cx);
        let body = window.find("settings-scroll-body").bounds();
        let target = window.find(id).bounds();
        let offset = body.origin.y - target.origin.y + px(gap_above);
        let current = content.read(cx).settings_scroll.offset().y;
        set_capture_settings_offset(&content, window, cx, current + offset);
        window.render_frame(cx);
    })
    .map_err(|error| format!("positioning {id}: {error}"))?;
    wait(cx, 80).await;
    Ok(())
}

async fn click_capture(
    cx: &mut gpui_kit::AsyncApp,
    window: &CaptureWindow,
    id: &'static str,
) -> Result<(), String> {
    for _ in 0..4 {
        let offset = cx
            .update_window(window.handle, |_, window, cx| {
                window.render_frame(cx);
                let target = window.find(id).bounds();
                let body = window.find("settings-scroll-body").bounds();
                body.origin.y + body.size.height / 2. - target.origin.y - target.size.height / 2.
            })
            .map_err(|error| format!("positioning {id} for capture: {error}"))?;
        if f32::from(offset).abs() <= 4. {
            break;
        }
        let content = window.content.clone();
        cx.update_window(window.handle, move |_, window, cx| {
            let current = content.read(cx).settings_scroll.offset().y;
            set_capture_settings_offset(&content, window, cx, current + offset);
            window.render_frame(cx);
        })
        .map_err(|error| format!("positioning {id} for capture: {error}"))?;
        wait(cx, 40).await;
    }
    cx.update_window(window.handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .map_err(|error| format!("clicking {id}: {error}"))?;
    wait(cx, 180).await;
    Ok(())
}

fn set_capture_settings_offset(
    content: &gpui_kit::Entity<InventoryView>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    target: Pixels,
) {
    let max = content.read(cx).settings_scroll.max_offset().y;
    let clamped = target.clamp(-max, px(0.));
    if content.read(cx).settings_scroll.offset().y != clamped {
        content.update(cx, |view, cx| {
            view.settings_scroll.set_offset(point(px(0.), clamped));
            cx.notify();
        });
        window.render_frame(cx);
    }
}

async fn wait(cx: &gpui_kit::AsyncApp, milliseconds: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(milliseconds))
        .await;
}

fn save_capture(
    cx: &mut gpui_kit::AsyncApp,
    window: &CaptureWindow,
    path: PathBuf,
    scale: f32,
) -> Result<(), String> {
    save_window_png(
        cx,
        window.handle,
        path,
        (CAPTURE_WIDTH * scale).round() as u32,
        (CAPTURE_HEIGHT * scale).round() as u32,
    )
}

fn save_window_png(
    cx: &mut gpui_kit::AsyncApp,
    handle: gpui_kit::AnyWindowHandle,
    path: PathBuf,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let image = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_to_image()
        })
        .map_err(|error| format!("reading capture window: {error}"))?
        .map_err(|error| format!("rendering capture window: {error}"))?;
    if width > image.width() || height > image.height() {
        return Err(format!(
            "{} rendered at {}x{}, smaller than the requested {width}x{height}",
            path.display(),
            image.width(),
            image.height()
        ));
    }
    let image = if image.width() == width && image.height() == height {
        image
    } else {
        image::imageops::crop_imm(&image, 0, 0, width, height).to_image()
    };
    let first = *image.get_pixel(0, 0);
    if image.pixels().all(|pixel| *pixel == first) {
        return Err(format!("{} rendered a blank image", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("creating {}: {error}", parent.display()))?;
    }
    image
        .save(&path)
        .map_err(|error| format!("saving {}: {error}", path.display()))?;
    eprintln!(
        "rendered {} ({}x{})",
        path.display(),
        image.width(),
        image.height()
    );
    Ok(())
}

struct FakeIconSource {
    icons: Vec<AppIcon>,
}

impl IconSource for FakeIconSource {
    fn load(&self, _apps: Arc<[InstalledApp]>) -> Vec<AppIcon> {
        self.icons.clone()
    }
}

fn open_view_with_icons(
    cx: &mut TestAppContext,
    source: FakeSource,
    icons: Vec<AppIcon>,
    locale: Locale,
) -> (
    gpui_kit::Entity<InventoryView>,
    &mut gpui_kit::VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    cx.add_window_view(move |window, cx| {
        InventoryView::new_with_sources(
            window,
            cx,
            Arc::new(source),
            Arc::new(FakeIconSource { icons }),
            locale,
        )
    })
}

#[test]
fn icon_textures_convert_rgba_to_bgra_and_reject_invalid_buffers() {
    let icon = AppIcon {
        app_id: "contoso".to_string(),
        width: 2,
        height: 1,
        rgba: vec![10, 20, 30, 255, 1, 2, 3, 4],
    };
    let texture = texture_from_icon(&icon).expect("valid icon");
    assert_eq!(texture.frame_count(), 1);
    assert_eq!(
        texture.as_bytes(0).expect("frame bytes"),
        &[30, 20, 10, 255, 3, 2, 1, 4]
    );

    let invalid = AppIcon {
        rgba: vec![0; 3],
        ..icon
    };
    assert!(texture_from_icon(&invalid).is_none());
}

#[gpui_kit::test]
fn loads_icons_in_background_and_keeps_avatar_fallback(cx: &mut TestAppContext) {
    let icons = vec![
        AppIcon {
            app_id: "contoso".to_string(),
            width: 2,
            height: 2,
            rgba: [200, 100, 50, 255].repeat(4),
        },
        AppIcon {
            app_id: "fabrikam".to_string(),
            width: 2,
            height: 2,
            rgba: vec![0; 3],
        },
    ];
    let (view, cx) = open_view_with_icons(cx, FakeSource::ok(fixture_apps()), icons, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.icons.len(), 1);
        assert!(view.icons.contains_key("contoso"));
        assert!(!view.icons.contains_key("fabrikam"));
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        assert_eq!(view.selected_id.as_deref(), Some("contoso"));
    });
}

#[gpui_kit::test]
fn loads_in_background_filters_and_clears_filters(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::ZhCn);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    view.read_with(cx, |view, cx| {
        let table = view.table.read(cx);
        assert!(!view.loading);
        assert!(view.error.is_none());
        assert_eq!(table.delegate().rows_count(cx), 2);
        assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
        assert_eq!(table.selected_row(), Some(0));
        assert_eq!(view.selected_id.as_deref(), Some("contoso"));
    });

    cx.update(|window, _| {
        let root = window.find("unis-inventory");
        assert!(root.bounds().size.width > px(0.));
        assert!(window.try_find("search-container").is_some());
        assert!(window.try_find("list-area").is_some());
        assert!(window.try_find("details-pane").is_some());
    });

    cx.simulate_input("fabrikam");
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.filter.query, "fabrikam");
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(table.delegate().app_id_at(0), Some("fabrikam"));
        assert_eq!(view.selected_id.as_deref(), Some("fabrikam"));
    });

    cx.simulate_input(" no-such-app");
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("clear-filters").is_some());
        window.click("clear-filters", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert!(view.filter.query.is_empty());
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });

    cx.update(|window, cx| {
        window.click("filter-chip-large", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.filter.quick, unis_core::QuickFilter::Large);
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 0);
    });
    cx.update(|window, cx| {
        assert!(window.try_find("clear-filters").is_some());
        window.click("clear-filters", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.filter.quick, unis_core::QuickFilter::All);
        assert!(view.filter.query.is_empty());
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });
}

#[gpui_kit::test]
fn top_navigation_switches_software_components_and_updates(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("nav-system-components", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::SystemComponents);
        assert_eq!(view.filter.category, AppCategory::SystemComponents);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(table.delegate().app_id_at(0), Some("system"));
    });

    cx.update(|window, cx| {
        window.click("nav-updates", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Updates);
        assert_eq!(view.filter.category, AppCategory::Updates);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(table.delegate().app_id_at(0), Some("update"));
    });

    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Software);
        assert_eq!(view.filter.category, AppCategory::Software);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 2);
    });
}

#[gpui_kit::test]
fn top_navigation_separates_store_apps_from_desktop_software(cx: &mut TestAppContext) {
    let desktop = app("contoso", "Contoso Editor");
    let store = appx_app("Contoso.Notes", "Contoso Notes");
    let (view, cx) = open_view(cx, FakeSource::ok(vec![desktop, store]), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Software);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
    });
    cx.update(|window, _| {
        assert!(window.try_find("nav-software").is_some());
        assert!(window.try_find("nav-store-apps").is_some());
    });

    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::StoreApps);
        assert_eq!(view.filter.category, AppCategory::StoreApps);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(
            table.delegate().app_id_at(0),
            Some("appx:Contoso.Notes_8wekyb3d8bbwe")
        );
        assert_eq!(
            view.selected_id.as_deref(),
            Some("appx:Contoso.Notes_8wekyb3d8bbwe")
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("manage-appx").is_some());
        assert!(window.try_find("uninstall-app").is_none());
    });

    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Software);
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 1);
        assert_eq!(table.delegate().app_id_at(0), Some("contoso"));
    });
}

#[gpui_kit::test]
fn clicking_a_column_header_toggles_between_descending_and_ascending(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    settle_scroll(cx);

    view.read_with(cx, |view, cx| {
        let table = view.table.read(cx);
        assert!(!table.delegate().sort_explicit);
        assert_eq!(view.selected_id.as_deref(), Some("contoso"));
    });

    cx.update(|window, cx| {
        window.click(("app-sort-header", 3_usize), cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let table = view.table.read(cx);
        let delegate = table.delegate();
        assert!(delegate.sort_explicit);
        assert_eq!(delegate.sort.key, AppSortKey::Size);
        assert_eq!(delegate.sort.direction, SortDirection::Descending);
        assert_eq!(delegate.app_id_at(0), Some("contoso"));
        assert_eq!(delegate.app_id_at(1), Some("fabrikam"));
        assert_eq!(delegate.selected_id.as_deref(), Some("contoso"));
        assert_eq!(table.selected_row(), delegate.row_of_id("contoso"));
    });

    cx.update(|window, cx| {
        window.click(("app-sort-header", 3_usize), cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let table = view.table.read(cx);
        let delegate = table.delegate();
        assert_eq!(delegate.sort.key, AppSortKey::Size);
        assert_eq!(delegate.sort.direction, SortDirection::Ascending);
        assert_eq!(delegate.app_id_at(0), Some("fabrikam"));
        assert_eq!(delegate.app_id_at(1), Some("contoso"));
        assert_eq!(view.selected_id.as_deref(), Some("contoso"));
        assert_eq!(table.selected_row(), delegate.row_of_id("contoso"));
    });

    cx.update(|window, cx| {
        window.click(("app-sort-header", 3_usize), cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let delegate = view.table.read(cx).delegate();
        assert_eq!(delegate.sort.direction, SortDirection::Descending);
    });

    cx.update(|window, cx| {
        window.click(("app-sort-header", 0_usize), cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let delegate = view.table.read(cx).delegate();
        assert_eq!(delegate.sort.key, AppSortKey::Name);
        assert_eq!(delegate.sort.direction, SortDirection::Descending);
        assert_eq!(delegate.app_id_at(0), Some("fabrikam"));
        assert_eq!(delegate.app_id_at(1), Some("contoso"));
    });
}

#[gpui_kit::test]
fn keyboard_switches_top_pages_while_search_is_focused(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.simulate_keystrokes("ctrl-tab");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::StoreApps);
    });
    cx.simulate_keystrokes("ctrl-3");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::SystemComponents);
    });
    cx.simulate_keystrokes("ctrl-4");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Updates);
    });
    cx.simulate_keystrokes("ctrl-5");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::History);
    });
    cx.simulate_keystrokes("ctrl-6");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });
    cx.simulate_keystrokes("ctrl-7");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
    cx.simulate_keystrokes("ctrl-shift-tab");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });
    cx.simulate_keystrokes("ctrl-2");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::StoreApps);
    });
    cx.simulate_keystrokes("ctrl-1");
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Software);
    });
}

#[gpui_kit::test]
fn toggles_language_and_theme(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::ZhCn);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("language-toggle", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.locale, Locale::En);
        assert_eq!("en", view.locale.code());
        assert_eq!(
            view.search.read(cx).presentation().placeholder().as_ref(),
            "Search name, publisher, version, or location"
        );
        assert_eq!(
            view.table.read(cx).delegate().cell_text(0, 0).as_deref(),
            Some("Contoso Editor")
        );
    });
    cx.update(|window, cx| {
        window.click("language-toggle", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));

    cx.update(|_, cx| assert!(!cx.theme().is_dark()));
    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|_, cx| assert!(!cx.theme().is_dark()));
}

#[gpui_kit::test]
fn loads_saved_settings_and_applies_them(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        language: Some(AppLanguage::En),
        theme: ThemePreference::Dark,
        include_system_and_updates: true,
        column_widths: ColumnWidths::from_array([320, 210, 140, 100, 150]),
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::ZhCn,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.locale, Locale::En);
        assert_eq!(view.settings.language, Some(AppLanguage::En));
        assert_eq!(view.settings.theme, ThemePreference::Dark);
        assert_eq!(view.filter.category, AppCategory::Software);
        assert!(
            view.settings.include_system_and_updates,
            "legacy preference stays readable without changing the default page"
        );
        let table = view.table.read(cx);
        assert_eq!(table.delegate().rows_count(cx), 2);
        assert_eq!(table.col_width(0), Some(px(320.)));
        assert_eq!(table.col_width(1), Some(px(210.)));
        assert_eq!(table.col_width(4), Some(px(150.)));
        assert_eq!(
            view.search.read(cx).presentation().placeholder().as_ref(),
            "Search name, publisher, version, or location"
        );
    });
    assert!(
        backend.saved().is_empty(),
        "loading settings must not rewrite the file"
    );
}

#[gpui_kit::test]
fn settings_page_updates_persists_and_resets_preferences(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::ZhCn,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert!(view.modal.is_none());
    });
    cx.update(|window, _| {
        for id in [
            "settings-cat-general",
            "settings-cat-appearance",
            "settings-cat-uninstall",
            "settings-cat-safety",
            "settings-cat-diagnostics",
            "settings-cat-about",
            "settings-language-zh",
            "settings-language-en",
            "settings-reset-columns",
            "settings-reset",
            "settings-reset-appearance",
        ] {
            assert!(window.try_find(id).is_some(), "{id} is missing");
        }
        assert!(
            window
                .try_find("settings-show-system-and-updates")
                .is_none()
        );
        assert!(window.try_find("settings-done").is_none());
        assert!(window.try_find("settings-page").is_some());
    });

    cx.update(|window, cx| {
        window.click("settings-language-en", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::En));
    assert_eq!(
        backend.last_saved().and_then(|settings| settings.language),
        Some(AppLanguage::En)
    );

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        for id in [
            "settings-theme-system",
            "settings-theme-light",
            "settings-theme-dark",
        ] {
            assert!(window.try_find(id).is_some(), "{id} is missing");
        }
        window.click("settings-theme-dark", cx);
        window.render_frame(cx);
        window.click("settings-cat-general", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    assert_eq!(
        backend.last_saved().map(|settings| settings.theme),
        Some(ThemePreference::Dark)
    );

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_column_widths(&[px(340.), px(220.), px(120.), px(100.), px(130.)], cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        backend
            .last_saved()
            .map(|settings| settings.column_widths.to_array()),
        Some([340, 220, 120, 100, 130])
    );
    cx.update(|window, cx| {
        window.scroll(
            "settings-scroll-body",
            ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("settings-reset-columns", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|settings| settings.column_widths),
        Some(ColumnWidths::default())
    );
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).col_width(0), Some(px(260.)));
    });

    cx.update(|window, cx| {
        window.click("settings-reset", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(!cx.theme().is_dark()));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.locale, Locale::ZhCn);
        assert_eq!(view.settings, UiSettings::default());
        assert_eq!(view.filter.category, AppCategory::Software);
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert!(view.modal.is_none());
        assert!(view.settings_error.is_none());
    });
    assert_eq!(backend.resets(), 1);

    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Software);
        assert_eq!(view.filter.category, AppCategory::Software);
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn title_bar_toggles_are_saved(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (_view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::ZhCn,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("language-toggle", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().and_then(|settings| settings.language),
        Some(AppLanguage::En)
    );

    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|settings| settings.theme),
        Some(ThemePreference::Dark)
    );
}

#[gpui_kit::test]
fn column_widths_are_clamped_and_persisted(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_column_widths(&[px(9_999.), px(-5.), px(120.), px(100.), px(130.)], cx);
        });
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("widths saved");
    assert_eq!(saved.column_widths.to_array(), [600, 100, 120, 100, 130]);
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.settings.column_widths.to_array(),
            [600, 100, 120, 100, 130]
        );
        let table = view.table.read(cx);
        assert_eq!(table.col_width(0), Some(px(600.)));
        assert_eq!(table.col_width(1), Some(px(100.)));
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_column_widths(&[px(300.), px(200.), px(120.), px(100.), px(130.)], cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        backend
            .last_saved()
            .map(|settings| settings.column_widths.to_array()),
        Some([300, 200, 120, 100, 130])
    );
}

#[gpui_kit::test]
fn settings_errors_fall_back_without_blocking_the_interface(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::failing_load("settings unreadable"));
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.locale, Locale::En);
        assert!(view.settings_error.is_some());
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });

    backend.set_save_error(Some("access denied"));
    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.theme, ThemePreference::Dark);
        assert!(view.settings_error.is_some());
    });
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));

    backend.set_save_error(None);
    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-theme-light", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.settings.theme, ThemePreference::Light);
        assert!(view.settings_error.is_none());
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert!(view.modal.is_none());
        assert!(view.table.read(cx).delegate().rows_count(cx) == 2);
    });
}

#[gpui_kit::test]
fn leaving_settings_returns_to_the_software_list(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert!(view.modal.is_none());
    });
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Software);
        assert_eq!(view.filter.category, AppCategory::Software);
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn settings_page_fits_at_supported_scales(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let handle = cx.windows()[0];
    for (locale_id, expected_locale) in [
        ("settings-language-en", Locale::En),
        ("settings-language-zh", Locale::ZhCn),
    ] {
        cx.simulate_window_scale_factor_change(handle, 1.0);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(locale_id, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.locale, expected_locale));

        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let page = window.find("settings-page").bounds();
                assert!(page.origin.x >= px(0.) && page.origin.y >= px(0.));
                assert!(page.origin.x + page.size.width <= px(901.));
                assert!(page.origin.y + page.size.height <= px(561.));
                for id in [
                    "settings-cat-general",
                    "settings-cat-appearance",
                    "settings-language-en",
                    "settings-language-zh",
                    "settings-reset",
                    "settings-reset-appearance",
                ] {
                    let control = window.find(id).bounds();
                    assert!(control.size.width > px(0.), "{id} visible at {scale}");
                    assert!(
                        control.origin.x + control.size.width <= px(901.),
                        "{id} inside width at {scale}"
                    );
                    assert!(
                        control.origin.y + control.size.height <= px(561.),
                        "{id} inside height at {scale}"
                    );
                }
                window.click("settings-cat-appearance", cx);
                window.render_frame(cx);
                let theme_control = window.find("settings-theme-system").bounds();
                assert!(
                    theme_control.size.width > px(0.),
                    "settings-theme-system visible at {scale}"
                );
                assert!(
                    theme_control.origin.x + theme_control.size.width <= px(901.),
                    "settings-theme-system inside width at {scale}"
                );
                assert!(
                    theme_control.origin.y + theme_control.size.height <= px(561.),
                    "settings-theme-system inside height at {scale}"
                );
                window.click("settings-cat-general", cx);
                window.render_frame(cx);
            });
        }
    }
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
}

#[gpui_kit::test]
fn short_settings_page_scrolls_to_reach_the_column_reset(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        column_widths: ColumnWidths::from_array([320, 210, 140, 100, 150]),
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        let body = window.find("settings-scroll-body").bounds();
        let reset = window.find("settings-reset-columns").bounds();
        assert!(
            reset.origin.y + reset.size.height > body.origin.y + body.size.height,
            "the column reset starts below the folded settings body: {reset:?} vs {body:?}"
        );
        window.scroll(
            "settings-scroll-body",
            ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    cx.update(|window, cx| {
        let body = window.find("settings-scroll-body").bounds();
        let reset = window.find("settings-reset-columns").bounds();
        assert!(
            reset.origin.y + reset.size.height <= body.origin.y + body.size.height,
            "scrolling reveals the column reset: {reset:?} vs {body:?}"
        );
        window.click("settings-reset-columns", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|settings| settings.column_widths),
        Some(ColumnWidths::default())
    );
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    let list_width = cx.update(|window, _| window.find("list-area").bounds().size.width);
    view.read_with(cx, |view, cx| {
        assert_eq!(view.settings.column_widths, ColumnWidths::default());
        let fitted = super::fit_column_widths(ColumnWidths::default(), f32::from(list_width));
        assert_eq!(
            view.table.read(cx).col_width(0),
            Some(px(f32::from(fitted.name)))
        );
        assert!(fitted.name < unis_core::NAME_COLUMN_DEFAULT_WIDTH);
    });
}

#[gpui_kit::test]
fn settings_scrollbar_stays_at_the_page_edge_while_content_is_centered(cx: &mut TestAppContext) {
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        Arc::new(MemorySettingsBackend::default()),
    );
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(1255.), px(858.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });

    cx.update(|window, cx| {
        let body = window.find("settings-scroll-body").bounds();
        let area = window.find("settings-scroll-area").bounds();
        let content = window.find("settings-content-column").bounds();
        let body_center = body.origin.x + body.size.width / 2.;
        let content_center = content.origin.x + content.size.width / 2.;
        assert!(
            content.size.width <= metrics::SETTINGS_CONTENT_WIDTH + px(1.),
            "the settings column should stay compact: {content:?}"
        );
        assert!(
            (content_center - body_center).abs() <= px(1.),
            "the settings column should stay centered in the page: {content:?} vs {body:?}"
        );
        assert_eq!(
            area.origin, body.origin,
            "the scroll surface should start at the left edge of the page: {area:?} vs {body:?}"
        );
        assert_eq!(
            area.size, body.size,
            "the scroll surface should span the full page width: {area:?} vs {body:?}"
        );
        window.scroll(
            "settings-scroll-body",
            ScrollDelta::Pixels(point(px(0.), px(-600.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    view.read_with(cx, |view, _| {
        assert!(view.settings_scroll.offset().y < px(0.));
    });
    cx.update(|window, _| {
        let body = window.find("settings-scroll-body").bounds();
        let overlay = window.find("settings-scrollbar-overlay").bounds();
        assert_eq!(
            overlay.origin, body.origin,
            "the scrollbar overlay must stay anchored to the page viewport"
        );
        assert_eq!(
            overlay.size, body.size,
            "the scrollbar track must reach the page edge and span the full viewport after scrolling"
        );
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
}

#[gpui_kit::test]
fn appearance_settings_apply_persist_and_reset_only_appearance(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let system = SystemAppearance::default();
    let appearance = SharedAppearanceSource::new(system);
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::ZhCn,
        backend.clone(),
        appearance,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.simulate_accessibility_activation();

    cx.update(|window, _| {
        for id in [
            "settings-theme-system",
            "settings-theme-light",
            "settings-theme-dark",
            "settings-base-neutral",
            "settings-base-cool",
            "settings-base-warm",
            "settings-base-sage",
            "settings-base-custom",
            "settings-accent-system",
            "settings-accent-blue",
            "settings-accent-teal",
            "settings-accent-violet",
            "settings-accent-amber",
            "settings-accent-rose",
            "settings-accent-custom",
            "settings-material-system",
            "settings-material-solid",
            "settings-material-mica",
            "settings-motion-system",
            "settings-motion-full",
            "settings-motion-reduced",
            "settings-motion-off",
            "settings-reset-appearance",
            "settings-reset",
        ] {
            assert!(window.try_find(id).is_some(), "{id} is missing");
        }
    });

    // Unrelated preferences are set first, so the appearance assertions
    // below prove that appearance saves never overwrite them.
    cx.update(|window, cx| {
        window.click("settings-cat-general", cx);
        window.render_frame(cx);
        window.click("settings-language-en", cx);
        window.render_frame(cx);
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_column_widths(&[px(340.), px(220.), px(120.), px(100.), px(130.)], cx);
        });
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        window.click("settings-theme-dark", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    let themed = view.read_with(cx, |view, _| view.settings.appearance());
    assert_eq!(themed.theme, ThemePreference::Dark);
    assert_eq!(
        view.read_with(cx, |view, _| view.resolved_appearance.palette),
        themed.resolve(&system).palette
    );
    assert_eq!(
        backend.last_saved().map(|settings| settings.theme),
        Some(ThemePreference::Dark)
    );

    cx.update(|window, cx| {
        window.click("settings-base-warm", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.base_palette, BasePalettePreference::Warm);
        assert_eq!(
            view.resolved_appearance.palette.background,
            AppearanceSettings {
                theme: ThemePreference::Dark,
                base_palette: BasePalettePreference::Warm,
                ..AppearanceSettings::default()
            }
            .resolve(&system)
            .palette
            .background
        );
    });
    assert_eq!(
        backend.last_saved().map(|settings| settings.base_palette),
        Some(BasePalettePreference::Warm)
    );

    let before_accent = view.read_with(cx, |view, _| view.resolved_appearance.palette);
    cx.update(|window, cx| {
        window.click("settings-accent-violet", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.accent,
            AccentPreference::Preset(AccentPreset::Violet)
        );
        assert_ne!(
            view.resolved_appearance.palette.accent,
            before_accent.accent
        );
        assert_eq!(
            view.resolved_appearance.palette.danger,
            before_accent.danger
        );
        assert_eq!(
            view.resolved_appearance.palette.danger_foreground,
            before_accent.danger_foreground
        );
        assert_eq!(
            view.resolved_appearance.palette.warning,
            before_accent.warning
        );
        assert_eq!(
            view.resolved_appearance.palette.success,
            before_accent.success
        );
    });
    assert_eq!(
        backend.last_saved().map(|settings| settings.accent),
        Some(AccentPreference::Preset(AccentPreset::Violet))
    );

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-motion-off", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.motion, MotionPreference::Off);
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        assert!(view.resolved_appearance.material == EffectiveWindowMaterial::Solid);
    });
    cx.update(|_, cx| {
        let motion = &cx.theme().motion;
        assert_eq!(motion.duration_fast, Duration::ZERO);
        assert_eq!(motion.duration_normal, Duration::ZERO);
        assert_eq!(motion.duration_slow, Duration::ZERO);
        assert_eq!(motion.distance_short, rems(0.));
        assert_eq!(motion.distance_medium, rems(0.));
        assert!(
            cx.reduce_motion(),
            "off also stops framework indicators and transitions"
        );
    });

    cx.update(|window, cx| {
        window.click("settings-material-solid", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.material, WindowMaterialPreference::Solid);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
    });

    let saved = backend.last_saved().expect("appearance saved");
    assert_eq!(saved.language, Some(AppLanguage::En));
    assert_eq!(saved.column_widths.to_array(), [340, 220, 120, 100, 130]);
    assert_eq!(saved.theme, ThemePreference::Dark);
    assert_eq!(saved.base_palette, BasePalettePreference::Warm);
    assert_eq!(saved.accent, AccentPreference::Preset(AccentPreset::Violet));
    assert_eq!(saved.material, WindowMaterialPreference::Solid);
    assert_eq!(saved.motion, MotionPreference::Off);

    cx.update(|window, cx| {
        window.click("settings-reset-appearance", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.appearance(), AppearanceSettings::default());
        assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
        assert_eq!(view.locale, Locale::En);
        assert_eq!(view.filter.category, AppCategory::Software);
        assert_eq!(
            view.settings.column_widths.to_array(),
            [340, 220, 120, 100, 130]
        );
    });
    cx.update(|_, cx| assert!(!cx.theme().is_dark()));
    let saved = backend.last_saved().expect("appearance reset saved");
    assert_eq!(saved.appearance(), AppearanceSettings::default());
    assert_eq!(saved.language, Some(AppLanguage::En));
    assert_eq!(saved.column_widths.to_array(), [340, 220, 120, 100, 130]);
    assert_eq!(
        backend.resets(),
        0,
        "resetting appearance must not delete the settings file"
    );

    // Full reset still clears everything, including the unrelated
    // preferences preserved by the appearance-only reset.
    cx.update(|window, cx| {
        window.click("settings-reset", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings, UiSettings::default());
        assert_eq!(view.filter.category, AppCategory::Software);
        assert_eq!(view.settings.column_widths, ColumnWidths::default());
    });
    assert_eq!(backend.resets(), 1);
}

#[gpui_kit::test]
fn appearance_follows_windows_changes_and_high_contrast_overrides(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let source = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        source.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Mica
        );
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
        assert_eq!(
            view.resolved_appearance.requested_accent,
            ColorHex::from_rgb(0x00, 0x67, 0xC0)
        );
        let tokens = theme::tokens(cx);
        assert_eq!(tokens.chrome.a, 0.);
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &tokens).a,
            0.
        );
    });
    cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 0.));

    // Windows switches to dark, drops animations, and turns transparency
    // off while the user follows system for every appearance group.
    source.set(SystemAppearance {
        theme: SystemTheme::Dark,
        accent: ColorHex::from_rgb(0xB4, 0x2B, 0x61),
        transparency_enabled: false,
        animations_enabled: false,
        ..supported_mica_system()
    });
    pump_appearance(cx);
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.settings.appearance(),
            AppearanceSettings::default(),
            "following Windows never rewrites the stored choices"
        );
        assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Dark);
        assert_eq!(
            view.resolved_appearance.requested_accent,
            ColorHex::from_rgb(0xB4, 0x2B, 0x61)
        );
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(
            view.resolved_appearance.material_fallback,
            Some(MaterialUnavailableReason::TransparencyDisabled)
        );
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        let tokens = theme::tokens(cx);
        assert_eq!(tokens.chrome.a, 1.);
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &tokens).a,
            1.
        );
    });
    cx.update(|_, cx| {
        assert!(cx.theme().is_dark());
        assert_eq!(cx.theme().title_bar.a, 1.);
        assert_eq!(cx.theme().motion.duration_normal, Duration::ZERO);
        assert_eq!(cx.theme().motion.distance_short, rems(0.));
        assert!(cx.reduce_motion());
    });

    // High contrast takes over colors and material even when the user
    // selected specific values, and the options are disabled with a
    // screen-reader reason instead of silently doing nothing.
    let contrast = SystemHighContrastColors::default();
    source.set(SystemAppearance {
        high_contrast: Some(contrast),
        ..supported_mica_system()
    });
    pump_appearance(cx);
    view.read_with(cx, |view, _| {
        assert!(view.resolved_appearance.high_contrast);
        assert_eq!(
            view.resolved_appearance.palette.background,
            contrast.background
        );
        assert_eq!(view.resolved_appearance.palette.text, contrast.text);
        assert_eq!(view.resolved_appearance.palette.accent, contrast.highlight);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(
            view.resolved_appearance.material_fallback,
            Some(MaterialUnavailableReason::HighContrast)
        );
    });
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.simulate_accessibility_activation();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        let theme_dark = window.find("settings-theme-dark");
        assert_eq!(theme_dark.disabled(), Some(true));
        assert!(
            theme_dark
                .label()
                .unwrap_or_default()
                .contains("high contrast"),
            "{:?}",
            theme_dark.label()
        );
        let base_custom = window.find("settings-base-custom");
        assert_eq!(base_custom.disabled(), Some(true));
        assert!(
            base_custom
                .label()
                .unwrap_or_default()
                .contains("high contrast")
        );
        let accent_rose = window.find("settings-accent-rose");
        assert_eq!(accent_rose.disabled(), Some(true));
        assert!(
            accent_rose
                .label()
                .unwrap_or_default()
                .contains("high contrast")
        );
        let mica = window.find("settings-material-mica");
        assert_eq!(mica.disabled(), Some(true));
        assert!(mica.label().unwrap_or_default().contains("high contrast"));
        assert_ne!(
            window.find("settings-motion-off").disabled(),
            Some(true),
            "motion stays independent from the high-contrast override"
        );
        let tree = window.debug_a11y_tree_json().unwrap_or_default();
        assert!(tree.contains("high contrast"));
    });
    cx.update(|window, cx| {
        window.click("settings-theme-dark", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.theme, ThemePreference::System);
        assert!(view.resolved_appearance.high_contrast);
        assert_eq!(
            view.resolved_appearance.palette.background,
            contrast.background
        );
    });

    // Motion is still a user choice under high contrast and is saved.
    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-motion-off", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|settings| settings.motion),
        Some(MotionPreference::Off)
    );
    view.read_with(cx, |view, _| {
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        assert!(view.resolved_appearance.high_contrast);
    });

    // Turning high contrast off restores the followed system appearance
    // while keeping the explicit motion choice.
    source.set(supported_mica_system());
    pump_appearance(cx);
    view.read_with(cx, |view, cx| {
        assert!(!view.resolved_appearance.high_contrast);
        assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Mica
        );
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
        assert_eq!(theme::tokens(cx).chrome.a, 0.);
    });
}

#[gpui_kit::test]
fn loads_saved_appearance_and_explicit_choices_override_system(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        language: Some(AppLanguage::En),
        theme: ThemePreference::Light,
        base_palette: BasePalettePreference::Sage,
        accent: AccentPreference::Preset(AccentPreset::Teal),
        material: WindowMaterialPreference::Solid,
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let system = SystemAppearance {
        theme: SystemTheme::Dark,
        accent: ColorHex::from_rgb(0xB4, 0x2B, 0x61),
        transparency_enabled: true,
        animations_enabled: false,
        ..supported_mica_system()
    };
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::ZhCn,
        backend.clone(),
        SharedAppearanceSource::new(system),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| assert!(!cx.theme().is_dark()));
    view.read_with(cx, |view, _| {
        assert_eq!(view.locale, Locale::En);
        assert_eq!(
            view.settings.appearance(),
            AppearanceSettings {
                theme: ThemePreference::Light,
                base_palette: BasePalettePreference::Sage,
                surface_pattern: SurfacePattern::Solid,
                accent: AccentPreference::Preset(AccentPreset::Teal),
                material: WindowMaterialPreference::Solid,
                motion: MotionPreference::Full,
            }
        );
        let expected = view.settings.appearance().resolve(&system);
        assert_eq!(view.resolved_appearance.palette, expected.palette);
        assert_eq!(view.resolved_appearance.theme, ResolvedTheme::Light);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
        assert_eq!(
            view.resolved_appearance.requested_accent,
            AccentPreset::Teal.seed()
        );
    });
    cx.update(|_, cx| {
        assert!(cx.theme().motion.duration_normal > Duration::ZERO);
        assert!(cx.theme().motion.distance_short.0 > 0.);
        assert!(
            !cx.reduce_motion(),
            "an explicit Full choice overrides Windows animations being off"
        );
    });
    assert!(
        backend.saved().is_empty(),
        "loading saved appearance must not rewrite the file"
    );
}

#[gpui_kit::test]
fn mica_is_disabled_with_a_reason_until_real_support_exists(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let source = SharedAppearanceSource::new(SystemAppearance::default());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        source.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(
            mica_unavailable_reason(&view.system_appearance),
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
        assert!(!view.resolved_appearance.mica_available);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(
            view.resolved_appearance.material_fallback,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
        let tokens = theme::tokens(cx);
        assert_eq!(tokens.chrome.a, 1.);
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &tokens).a,
            1.
        );
    });
    cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 1.));
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.update(|window, _| {
        let mica = window.find("settings-material-mica");
        assert_eq!(mica.disabled(), Some(true));
        assert!(
            mica.label().unwrap_or_default().contains("Windows version"),
            "{:?}",
            mica.label()
        );
        assert_ne!(
            window.find("settings-material-solid").disabled(),
            Some(true)
        );
        assert_eq!(
            window.find("settings-material-acrylic").disabled(),
            Some(true)
        );
        assert_eq!(
            window.find("settings-material-mica-alt").disabled(),
            Some(true)
        );
    });
    cx.update(|window, cx| {
        window.click("settings-material-mica", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.material, WindowMaterialPreference::System);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
    });
    assert!(
        backend.saved().is_empty(),
        "a disabled material option must not change or save settings"
    );

    // Windows 11 22H2 with transparency enabled can render real Mica.
    source.set(supported_mica_system());
    pump_appearance(cx);
    view.read_with(cx, |view, cx| {
        assert!(view.resolved_appearance.mica_available);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Mica
        );
        assert_eq!(view.resolved_appearance.material_fallback, None);
        assert_eq!(view.settings.material, WindowMaterialPreference::System);
        let tokens = theme::tokens(cx);
        assert_eq!(tokens.chrome.a, 0.);
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &tokens).a,
            0.
        );
    });
    cx.update(|_, cx| assert_eq!(cx.theme().title_bar.a, 0.));
    cx.update(|window, _| {
        assert_ne!(window.find("settings-material-mica").disabled(), Some(true));
        assert_ne!(
            window.find("settings-material-acrylic").disabled(),
            Some(true)
        );
        assert_ne!(
            window.find("settings-material-mica-alt").disabled(),
            Some(true)
        );
    });
    cx.update(|window, cx| {
        window.click("settings-material-mica", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|settings| settings.material),
        Some(WindowMaterialPreference::Mica)
    );

    // Turning Windows transparency off falls back to a clear solid window
    // without discarding the saved Mica preference.
    source.set(SystemAppearance {
        transparency_enabled: false,
        ..supported_mica_system()
    });
    pump_appearance(cx);
    view.read_with(cx, |view, cx| {
        assert_eq!(view.settings.material, WindowMaterialPreference::Mica);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(
            view.resolved_appearance.material_fallback,
            Some(MaterialUnavailableReason::TransparencyDisabled)
        );
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &theme::tokens(cx)).a,
            1.
        );
    });
    cx.update(|window, _| {
        let mica = window.find("settings-material-mica");
        assert_eq!(mica.disabled(), Some(true));
        assert!(
            mica.label().unwrap_or_default().contains("transparency"),
            "{:?}",
            mica.label()
        );
        let current = window.find("settings-material-current");
        assert_eq!(
            current.label(),
            Some(
                "Current: solid window. Windows transparency effects are off; using solid instead."
            )
        );
    });

    // Choosing solid explicitly is not a fallback, so its current value
    // must not repeat the unavailable Mica explanation.
    cx.update(|window, cx| {
        window.click("settings-material-solid", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.material, WindowMaterialPreference::Solid);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Solid
        );
        assert_eq!(view.resolved_appearance.material_fallback, None);
    });
    cx.update(|window, _| {
        let current = window.find("settings-material-current");
        assert_eq!(current.label(), Some("Current: solid window."));
    });

    source.set(supported_mica_system());
    pump_appearance(cx);
    cx.update(|window, cx| {
        window.click("settings-material-mica", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.material, WindowMaterialPreference::Mica);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Mica
        );
    });
}

#[gpui_kit::test]
fn gradient_surfaces_and_acrylic_materials_persist_and_layer_with_tone(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let source = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        source,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-surface-gradient", cx);
        window.render_frame(cx);
        window.click("settings-material-acrylic", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.settings.appearance().surface_pattern,
            SurfacePattern::Gradient
        );
        assert_eq!(
            view.resolved_appearance.surface_pattern,
            SurfacePattern::Gradient
        );
        assert_eq!(view.settings.material, WindowMaterialPreference::Acrylic);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::Acrylic
        );
        assert_eq!(view.resolved_appearance.material_fallback, None);
        let tokens = theme::tokens(cx);
        assert_eq!(tokens.chrome.a, 0.);
        assert_eq!(
            theme::root_background(&view.resolved_appearance, &tokens).a,
            0.
        );
    });
    let saved = backend.last_saved().expect("appearance saved");
    assert_eq!(saved.surface_pattern, SurfacePattern::Gradient);
    assert_eq!(saved.material, WindowMaterialPreference::Acrylic);

    cx.update(|window, cx| {
        window.click("settings-material-mica-alt", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.material, WindowMaterialPreference::MicaAlt);
        assert_eq!(
            view.resolved_appearance.material,
            EffectiveWindowMaterial::MicaAlt
        );
    });
    cx.update(|window, _| {
        assert_eq!(
            window.find("settings-material-current").label(),
            Some("Current: Mica Alt backdrop.")
        );
    });
    assert_eq!(
        backend.last_saved().map(|settings| settings.material),
        Some(WindowMaterialPreference::MicaAlt)
    );
}

#[gpui_kit::test]
fn motion_levels_change_new_transitions_and_keep_static_state(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let source = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        source.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.simulate_accessibility_activation();

    view.read_with(cx, |view, _| {
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
    });
    cx.update(|_, cx| {
        let motion = &cx.theme().motion;
        assert!(motion.duration_fast > Duration::ZERO);
        assert!(motion.duration_normal > Duration::ZERO);
        assert!(motion.duration_slow > Duration::ZERO);
        assert!(motion.distance_short.0 > 0.);
        assert!(motion.distance_medium.0 > 0.);
    });
    let full = theme::motion_spec(EffectiveMotion::Full);
    let reduced = theme::motion_spec(EffectiveMotion::Reduced);
    let off = theme::motion_spec(EffectiveMotion::Off);
    assert!(full.modal_fade > reduced.modal_fade);
    assert!((full.modal_scale - 0.96).abs() < f32::EPSILON);
    assert!(full.modal_offset > px(0.));
    assert!(full.page_fade > Duration::ZERO);
    assert!(full.page_offset > px(0.));
    assert!(full.row_fade > Duration::ZERO);
    assert!(full.row_offset > px(0.));
    assert!(reduced.modal_fade > Duration::ZERO);
    assert!(reduced.page_fade > Duration::ZERO);
    assert_eq!(reduced.modal_offset, px(0.));
    assert_eq!(reduced.modal_scale, 1.0);
    assert_eq!(reduced.page_offset, px(0.));
    assert_eq!(reduced.row_offset, px(0.));
    assert!(reduced.row_fade > Duration::ZERO);
    assert_eq!(off.modal_fade, Duration::ZERO);
    assert_eq!(off.page_fade, Duration::ZERO);
    assert_eq!(off.page_offset, px(0.));
    assert_eq!(off.row_fade, Duration::ZERO);
    assert_eq!(off.row_settle, Duration::ZERO);

    cx.update(|window, cx| {
        window.click("settings-motion-reduced", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.motion, MotionPreference::Reduced);
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Reduced);
    });
    cx.update(|_, cx| {
        let motion = &cx.theme().motion;
        assert!(motion.duration_normal > Duration::ZERO);
        assert_eq!(motion.distance_short, rems(0.));
        assert_eq!(motion.distance_medium, rems(0.));
        assert!(cx.reduce_motion());
    });

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-motion-off", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.motion, MotionPreference::Off);
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
    });
    cx.update(|_, cx| {
        let motion = &cx.theme().motion;
        assert_eq!(motion.duration_fast, Duration::ZERO);
        assert_eq!(motion.duration_normal, Duration::ZERO);
        assert_eq!(motion.duration_slow, Duration::ZERO);
        assert_eq!(motion.distance_short, rems(0.));
        assert_eq!(motion.distance_medium, rems(0.));
        assert!(cx.reduce_motion());
    });

    // With motion off the settings content is still fully readable and
    // operable; motion never carries state on its own.
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-motion-off").is_some());
        assert!(window.try_find("settings-page").is_some());
    });

    // Follow Windows: disabling client-area animations maps to off,
    // re-enabling maps back to full, without rewriting the preference.
    cx.update(|window, cx| {
        window.click("settings-motion-system", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    source.set(SystemAppearance {
        animations_enabled: false,
        ..supported_mica_system()
    });
    pump_appearance(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.motion, MotionPreference::System);
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Off);
    });
    source.set(supported_mica_system());
    pump_appearance(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Full);
        assert_eq!(view.settings.motion, MotionPreference::System);
    });
    cx.update(|_, cx| {
        assert!(
            !cx.reduce_motion(),
            "re-enabling Windows animations restores full motion"
        );
    });
}

#[gpui_kit::test]
fn page_transition_honors_each_motion_level_without_spinning(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let appearance = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        appearance,
    );
    cx.run_until_parked();
    tall_settings_window(cx);
    settle_scroll(cx);

    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    let (started_at, level) = view.read_with(cx, |view, _| {
        let motion = view.page_motion.expect("page transition state");
        (motion.started_at, view.resolved_appearance.motion)
    });
    let initial_motion = theme::motion_spec(level);
    assert_eq!(level, EffectiveMotion::Full);
    assert_eq!(initial_motion.page_offset, px(10.));
    let initial_x = cx.update(|window, _| window.find("settings-page").bounds().origin.x);
    assert!(
        (initial_x - initial_motion.page_offset).abs() <= px(1.),
        "the new page starts offset: {initial_x:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(70));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let middle_x = cx.update(|window, _| window.find("settings-page").bounds().origin.x);
    assert!(middle_x > px(0.) && middle_x < initial_x);

    cx.executor().advance_clock(Duration::from_millis(120));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        assert_eq!(window.find("settings-page").bounds().origin.x, px(0.));
        assert_eq!(
            window.simulate_next_frame(cx),
            0,
            "a settled page must not keep requesting frames"
        );
    });
    view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));

    // Leaving and re-entering starts a fresh entrance.
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    let reopened_at = view.read_with(cx, |view, _| {
        view.page_motion
            .expect("reopened page transition")
            .started_at
    });
    assert!(
        reopened_at > started_at,
        "reopening starts a fresh entrance"
    );
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
        window.click("settings-motion-off", cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));
    cx.update(|window, cx| {
        assert_eq!(window.find("settings-page").bounds().origin.x, px(0.));
        assert!(
            window.simulate_next_frame(cx) > 0,
            "the tab list settles its tab stop on the next frame"
        );
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        assert_eq!(
            window.simulate_next_frame(cx),
            0,
            "with motion off the settled page requests no further frames"
        );
    });

    cx.update(|window, cx| {
        window.click("settings-motion-reduced", cx);
        window.render_frame(cx);
        window.click("nav-software", cx);
        window.render_frame(cx);
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    let reduced_level = view.read_with(cx, |view, _| {
        assert!(view.page_motion.is_some(), "reduced transition state");
        view.resolved_appearance.motion
    });
    assert_eq!(reduced_level, EffectiveMotion::Reduced);
    assert_eq!(theme::motion_spec(reduced_level).page_offset, px(0.));
    cx.update(|window, cx| {
        assert_eq!(
            window.find("settings-page").bounds().origin.x,
            px(0.),
            "reduced motion does not displace the page"
        );
        assert!(
            window.simulate_next_frame(cx) > 0,
            "reduced motion still fades"
        );
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(120));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(window.simulate_next_frame(cx), 0);
    });
    view.read_with(cx, |view, _| assert!(view.page_motion.is_none()));
}

#[gpui_kit::test]
fn settings_subpage_switches_animate_with_direction_and_settle(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        SharedAppearanceSource::new(supported_mica_system()),
    );
    cx.run_until_parked();
    tall_settings_window(cx);
    settle_scroll(cx);
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    });
    let direction = view.read_with(cx, |view, _| {
        view.settings_motion
            .expect("subpage transition state")
            .direction
    });
    assert_eq!(direction, 1.0);
    let initial_x = cx.update(|window, _| window.find("settings-content-motion").bounds().origin.x);
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let middle_x = cx.update(|window, _| window.find("settings-content-motion").bounds().origin.x);
    assert!(
        middle_x < initial_x,
        "forward switch glides back into place"
    );
    cx.executor().advance_clock(Duration::from_millis(120));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.settings_motion.is_none()));

    cx.update(|window, cx| {
        window.click("settings-cat-general", cx);
        window.render_frame(cx);
    });
    let backward = view.read_with(cx, |view, _| {
        view.settings_motion
            .expect("backward subpage transition")
            .direction
    });
    assert_eq!(backward, -1.0);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });

    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        window.click("settings-motion-off", cx);
        window.render_frame(cx);
        window.click("settings-cat-general", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.settings_motion.is_none()));
    cx.update(|window, cx| {
        assert_eq!(
            window.simulate_next_frame(cx),
            0,
            "motion off switches subpages immediately and requests no frame"
        );
    });
}

#[gpui_kit::test]
fn uninstall_modal_enters_as_one_surface_without_spinning(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        SharedAppearanceSource::new(supported_mica_system()),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    begin_uninstall(cx);
    let initial_motion = view.read_with(cx, |view, _| {
        let motion = view.modal_motion.expect("modal entrance state");
        assert_eq!(motion.spec, theme::motion_spec(EffectiveMotion::Full));
        motion.spec
    });
    let (initial_width, card_width) = cx.update(|window, _| {
        (
            window.find("modal-entrance").bounds().size.width,
            window.find("modal-card").bounds().size.width,
        )
    });
    assert!(
        (initial_width - card_width * initial_motion.modal_scale).abs() <= px(1.),
        "the whole modal starts at the configured scale: {initial_width:?} vs {card_width:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(110));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let middle_width = cx.update(|window, _| window.find("modal-entrance").bounds().size.width);
    assert!(middle_width > initial_width && middle_width < card_width);

    cx.executor().advance_clock(Duration::from_millis(140));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        assert_eq!(
            window.find("modal-entrance").bounds().size.width,
            card_width
        );
        assert_eq!(window.simulate_next_frame(cx), 0);
    });

    cx.update(|window, cx| {
        window.click("uninstall-cancel", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(view.modal_motion.is_none());
    });
}

#[gpui_kit::test]
fn settings_wheel_scroll_eases_without_backlog_only_in_full_motion(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        SharedAppearanceSource::new(supported_mica_system()),
    );
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| window.render_frame(cx));
    settle_scroll(cx);
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
    }

    for _ in 0..3 {
        cx.update(|window, cx| {
            window.scroll(
                "settings-scroll-body",
                ScrollDelta::Pixels(point(px(0.), px(-120.))),
                cx,
            );
        });
    }
    let start_offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
    assert_eq!(
        start_offset,
        px(0.),
        "wheel input is applied on later frames"
    );

    let mut previous = start_offset;
    let mut saw_intermediate = false;
    for _ in 0..50 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        let offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
        assert!(
            offset <= previous + px(0.01),
            "full-motion wheel scrolling stays monotonic: {previous:?} -> {offset:?}"
        );
        if offset < previous && offset > px(-150.) {
            saw_intermediate = true;
        }
        previous = offset;
    }
    assert!(
        saw_intermediate,
        "wheel scrolling has visible intermediate frames"
    );
    let settled = previous;
    assert!(
        settled <= px(-359.) && settled >= px(-361.),
        "rapid wheel input reaches its full target: {settled:?}"
    );
    cx.update(|window, cx| {
        assert_eq!(
            window.simulate_next_frame(cx),
            0,
            "settled smooth scrolling stops requesting frames"
        );
    });

    for (preference, expected) in [
        (MotionPreference::Reduced, px(-300.)),
        (MotionPreference::Off, px(-240.)),
    ] {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.set_motion_preference(preference, window, cx);
            });
            view.update(cx, |view, _| {
                view.settings_scroll.set_offset(point(px(0.), px(0.)));
            });
            window.render_frame(cx);
            window.scroll(
                "settings-scroll-body",
                ScrollDelta::Pixels(point(px(0.), expected)),
                cx,
            );
        });
        cx.run_until_parked();
        let offset = view.read_with(cx, |view, _| view.settings_scroll.offset().y);
        assert_eq!(
            offset, expected,
            "reduced and off motion scroll directly without gliding"
        );
        cx.update(|window, cx| {
            assert_eq!(window.simulate_next_frame(cx), 0);
        });
    }
}

#[gpui_kit::test]
fn custom_base_and_accent_colors_derive_readable_scales(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let system = SystemAppearance::default();
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        SharedAppearanceSource::new(system),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);

    // A color chosen in the custom base picker updates the window, saves,
    // and derives the whole surface scale instead of requiring per-color
    // configuration.
    let base_color = unis_core::Rgb::new(214, 168, 96);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let picker = view.base_picker.clone();
            picker.update(cx, |picker, cx| {
                picker.update_color(theme::color(base_color), window, cx);
            });
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.base_palette,
            BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
        );
        assert_eq!(
            view.resolved_appearance.palette,
            view.settings.appearance().resolve(&system).palette
        );
        assert_eq!(
            backend.last_saved().map(|settings| settings.base_palette),
            Some(BasePalettePreference::Custom(ColorHex::from_rgb(
                214, 168, 96
            )))
        );
    });

    // A bright, low-contrast custom accent is kept as the requested value
    // and resolved into an accessible scale with readable text and focus.
    let requested = ColorHex::from_rgb(255, 248, 0);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let picker = view.accent_picker.clone();
            picker.update(cx, |picker, cx| {
                picker.update_color(theme::color(unis_core::Rgb::new(255, 248, 0)), window, cx);
            });
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.accent, AccentPreference::Custom(requested));
        assert_eq!(view.resolved_appearance.requested_accent, requested);
        assert!(view.resolved_appearance.accent_adjusted);
        assert_ne!(view.resolved_appearance.resolved_accent, requested);
        let palette = view.resolved_appearance.palette;
        assert!(palette.accent.contrast(palette.surface) >= 3.0);
        assert!(palette.accent_foreground.contrast(palette.accent) >= 4.5);
        assert!(
            palette.focus.contrast(palette.background) >= 3.0
                && palette.focus.contrast(palette.surface) >= 3.0
        );
        let with_blue = AppearanceSettings {
            accent: AccentPreference::Preset(AccentPreset::Blue),
            ..view.settings.appearance()
        }
        .resolve(&system)
        .palette;
        assert_eq!(palette.danger, with_blue.danger);
        assert_eq!(palette.danger_foreground, with_blue.danger_foreground);
        assert_eq!(palette.warning, with_blue.warning);
        assert_eq!(palette.success, with_blue.success);
    });
    let saved = backend.last_saved().expect("custom accent saved");
    assert_eq!(saved.accent, AccentPreference::Custom(requested));
    assert_eq!(
        saved.base_palette,
        BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
    );

    // Choosing the system accent again restores following Windows and
    // keeps the saved custom base tone.
    cx.update(|window, cx| {
        window.click("settings-accent-system", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.accent, AccentPreference::System);
        assert_eq!(view.resolved_appearance.requested_accent, system.accent);
        assert_eq!(
            view.resolved_appearance.palette.accent,
            view.settings.appearance().resolve(&system).palette.accent
        );
        assert_eq!(
            view.settings.base_palette,
            BasePalettePreference::Custom(ColorHex::from_rgb(214, 168, 96))
        );
    });
}

#[gpui_kit::test]
fn appearance_changes_apply_when_background_save_fails(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    backend.set_save_error(Some("access denied"));
    let system = SystemAppearance::default();
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        SharedAppearanceSource::new(system),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);

    cx.update(|window, cx| {
        window.click("settings-base-sage", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(view.settings.base_palette, BasePalettePreference::Sage);
        assert_eq!(
            view.resolved_appearance.palette.background,
            AppearanceSettings {
                base_palette: BasePalettePreference::Sage,
                ..AppearanceSettings::default()
            }
            .resolve(&system)
            .palette
            .background
        );
        assert!(cx.theme().background == theme::color(view.resolved_appearance.palette.background));
        assert!(view.settings_error.is_some());
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert!(view.modal.is_none());
    });
    assert!(backend.saved().is_empty());
    cx.update(|window, _| assert!(window.try_find("settings-error").is_some()));

    backend.set_save_error(None);
    cx.update(|window, cx| {
        window.click("settings-motion-reduced", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.settings_error.is_none());
        assert_eq!(view.settings.base_palette, BasePalettePreference::Sage);
        assert_eq!(view.settings.motion, MotionPreference::Reduced);
    });
    let saved = backend.last_saved().expect("retry saved");
    assert_eq!(saved.base_palette, BasePalettePreference::Sage);
    assert_eq!(saved.motion, MotionPreference::Reduced);
}

#[gpui_kit::test]
fn appearance_options_are_labelled_and_keyboard_operable(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
        SharedAppearanceSource::new(SystemAppearance::default()),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);
    cx.update(|window, _| {
        for (id, label) in [
            ("settings-theme-system", "Follow system"),
            ("settings-theme-light", "Light"),
            ("settings-theme-dark", "Dark"),
            ("settings-base-neutral", "Neutral gray"),
            ("settings-base-sage", "Sage"),
            ("settings-accent-system", "Follow Windows accent color"),
            ("settings-accent-blue", "Blue"),
            ("settings-material-system", "Follow system"),
            ("settings-material-solid", "Solid"),
            ("settings-motion-system", "Follow Windows"),
            ("settings-motion-full", "Full"),
            ("settings-motion-reduced", "Reduced"),
            ("settings-motion-off", "Off"),
        ] {
            assert_eq!(window.find(id).label(), Some(label), "{id}");
        }
        assert_eq!(window.find("settings-theme-system").checked(), Some(true));
        assert_eq!(window.find("settings-accent-system").checked(), Some(true));
        assert_eq!(window.find("settings-motion-system").checked(), Some(true));
    });

    let mut reached = false;
    for _ in 0..80 {
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.render_frame(cx);
        });
        let focused = cx.update(|window, _| {
            window
                .try_find("settings-motion-reduced")
                .and_then(|snapshot| snapshot.focused())
                .unwrap_or(false)
        });
        if focused {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab must reach the motion options");
    let keystroke = cx.update(|_, cx| {
        Keystroke::parse_with_os("space", cx.platform_info().os).expect("valid keystroke")
    });
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
    cx.update(|window, cx| window.render_frame(cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.settings.motion, MotionPreference::Reduced);
        assert_eq!(view.resolved_appearance.motion, EffectiveMotion::Reduced);
    });
    assert_eq!(
        backend.last_saved().map(|settings| settings.motion),
        Some(MotionPreference::Reduced)
    );
    cx.update(|window, _| {
        assert_eq!(window.find("settings-motion-reduced").checked(), Some(true));
        assert_eq!(
            window.find("settings-motion-reduced").label(),
            Some("Reduced")
        );
    });
}

#[gpui_kit::test]
fn base_tone_previews_fit_at_supported_scales(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (_, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        SharedAppearanceSource::new(SystemAppearance::default()),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    tall_settings_window(cx);
    open_settings_panel(cx);
    let handle = cx.windows()[0];
    let previews = [
        ("settings-base-neutral", "settings-base-preview-neutral"),
        ("settings-base-cool", "settings-base-preview-cool"),
        ("settings-base-warm", "settings-base-preview-warm"),
        ("settings-base-sage", "settings-base-preview-sage"),
        ("settings-base-custom", "settings-base-preview-custom"),
    ];
    for locale_id in ["settings-language-en", "settings-language-zh"] {
        cx.simulate_window_scale_factor_change(handle, 1.0);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("settings-cat-general", cx);
            window.render_frame(cx);
            window.click(locale_id, cx);
            window.render_frame(cx);
            window.click("settings-cat-appearance", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let page = window.find("settings-page").bounds();
                for (tile_id, preview_id) in previews {
                    let tile = window.find(tile_id).bounds();
                    let preview = window.find(preview_id).bounds();
                    assert!(tile.size.width > px(0.), "{tile_id} visible at {scale}");
                    assert!(
                        preview.size.width > px(0.) && preview.size.height > px(0.),
                        "{preview_id} renders a preview at {scale}"
                    );
                    assert!(
                        preview.origin.x >= tile.origin.x - px(1.)
                            && preview.origin.x + preview.size.width
                                <= tile.origin.x + tile.size.width + px(1.),
                        "{preview_id} stays inside its tile at {scale}"
                    );
                    assert!(
                        preview.origin.x >= page.origin.x
                            && preview.origin.x + preview.size.width
                                <= page.origin.x + page.size.width + px(1.),
                        "{preview_id} stays inside the page at {scale}"
                    );
                }
            });
        }
    }
}

#[gpui_kit::test]
fn keyboard_moves_between_search_and_table(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let table = view.read(cx).table.clone();
        assert!(table.read(cx).focus_handle(cx).is_focused(window));
    });

    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let search = view.read(cx).search.clone();
        assert!(search.read(cx).focus_handle(cx).is_focused(window));
    });
}

#[gpui_kit::test]
fn shows_error_state_and_retries(cx: &mut TestAppContext) {
    let (view, cx) = open_view(
        cx,
        FakeSource::sequence([Err("registry read failed".to_string()), Ok(fixture_apps())]),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert!(view.snapshot.is_none());
        assert_eq!(view.error.as_deref(), Some("registry read failed"));
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 0);
    });

    cx.update(|window, cx| {
        window.click("retry-load", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert!(view.error.is_none());
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });
}

#[gpui_kit::test]
fn empty_inventory_shows_empty_state(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(Vec::new()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.snapshot.is_some());
        assert!(view.error.is_none());
    });
}

#[gpui_kit::test]
fn layout_keeps_list_and_details_visible_at_supported_scales(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let search = window.find("search-container").bounds();
            let list = window.find("list-area").bounds();
            let details = window.find("details-pane").bounds();
            assert!(search.size.width > px(100.), "search width at {scale}");
            assert!(list.size.width > px(100.), "list width at {scale}");
            assert!(list.size.height > px(100.), "list height at {scale}");
            assert!(details.size.width > px(200.), "details width at {scale}");
            assert!(details.size.height > px(300.), "details height at {scale}");
            assert!(
                list.origin.x + list.size.width <= details.origin.x + px(1.),
                "list overlaps details at {scale}"
            );
            assert!(
                details.origin.x + details.size.width <= px(901.),
                "details leaves window at {scale}"
            );
            let columns = view.read_with(cx, |view, cx| {
                view.table.read(cx).delegate().display_column_widths()
            });
            let columns_width: i32 = columns.to_array().into_iter().map(i32::from).sum();
            assert!(
                columns_width < i32::from(u16::MAX),
                "column widths overflow at {scale}"
            );
            assert!(
                px(columns_width as f32) <= list.size.width + px(1.),
                "columns ({columns_width}px) wider than the list ({}) at {scale}",
                list.size.width
            );
            for (width, minimum) in columns.to_array().into_iter().zip([
                unis_core::NAME_COLUMN_MIN_WIDTH,
                unis_core::PUBLISHER_COLUMN_MIN_WIDTH,
                unis_core::VERSION_COLUMN_MIN_WIDTH,
                unis_core::SIZE_COLUMN_MIN_WIDTH,
                unis_core::INSTALL_DATE_COLUMN_MIN_WIDTH,
            ]) {
                assert!(width >= minimum, "column below minimum at {scale}");
            }
        });
    }
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });
}

#[gpui_kit::test]
fn details_wheel_scroll_eases_and_resets_when_selection_changes(cx: &mut TestAppContext) {
    let mut apps = fixture_apps();
    let long_folder = format!(
        r"C:\Program Files\Contoso\{}",
        "Very Long Component Name\\".repeat(10)
    );
    apps[0].install_location = Some(PathBuf::from(&long_folder));
    apps[0].uninstall_string = Some(format!(r#""{long_folder}\uninstall.exe" /S"#));
    apps[0].quiet_uninstall_string = Some(format!(r#""{long_folder}\uninstall.exe" /S /quiet"#));
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(apps),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| window.render_frame(cx));
    settle_scroll(cx);
    view.read_with(cx, |view, _| {
        assert!(
            view.details_scroll.max_offset().y > px(240.),
            "the fixture must overflow the details pane"
        );
    });

    for _ in 0..2 {
        cx.update(|window, cx| {
            window.scroll(
                "app-details-scroll",
                ScrollDelta::Pixels(point(px(0.), px(-120.))),
                cx,
            );
        });
    }
    let start_offset = view.read_with(cx, |view, _| view.details_scroll.offset().y);
    assert_eq!(
        start_offset,
        px(0.),
        "wheel input is applied on later frames"
    );

    let mut previous = start_offset;
    let mut saw_intermediate = false;
    for _ in 0..50 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
        let offset = view.read_with(cx, |view, _| view.details_scroll.offset().y);
        assert!(
            offset <= previous + px(0.01),
            "details wheel scrolling stays monotonic: {previous:?} -> {offset:?}"
        );
        if offset < previous && offset > px(-180.) {
            saw_intermediate = true;
        }
        previous = offset;
    }
    assert!(
        saw_intermediate,
        "details wheel scrolling has visible intermediate frames"
    );
    assert!(
        previous <= px(-239.) && previous >= px(-241.),
        "rapid details wheel input reaches its full target: {previous:?}"
    );
    cx.update(|window, _| {
        let area = window.find("app-details-scroll-area").bounds();
        let overlay = window.find("app-details-scrollbar-overlay").bounds();
        assert_eq!(
            overlay.size, area.size,
            "the details scrollbar track must span the full viewport after scrolling"
        );
    });
    cx.update(|window, cx| {
        assert_eq!(
            window.simulate_next_frame(cx),
            0,
            "settled details scrolling stops requesting frames"
        );
    });

    cx.simulate_input("fabrikam");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.selected_id.as_deref(), Some("fabrikam"));
        assert_eq!(
            view.details_scroll.offset().y,
            px(0.),
            "changing the selected app returns details to the top"
        );
    });
}

#[gpui_kit::test]
fn details_copy_buttons_copy_full_values_or_hide_without_them(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    let expected = [
        (
            "copy-install-location",
            r"C:\Program Files\Contoso",
            "Copy “Install location”",
        ),
        (
            "copy-uninstall-command",
            r"C:\Program Files\Contoso\uninstall.exe",
            "Copy “Uninstall command”",
        ),
        (
            "copy-quiet-uninstall-command",
            r"C:\Program Files\Contoso\uninstall.exe /S",
            "Copy “Quiet uninstall command”",
        ),
    ];
    cx.update(|window, _| {
        assert!(window.try_find("app-details-scroll").is_some());
    });
    for (id, value, label) in expected {
        cx.update(|window, cx| {
            assert_eq!(window.find(id).label(), Some(label));
            window.click(id, cx);
            window.render_frame(cx);
        });
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(value),
            "{id} copies its whole value"
        );
    }

    cx.simulate_input("fabrikam");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.selected_id.as_deref(), Some("fabrikam"));
    });
    cx.update(|window, _| {
        assert!(window.try_find("copy-install-location").is_none());
        assert!(window.try_find("copy-uninstall-command").is_none());
        assert!(window.try_find("copy-quiet-uninstall-command").is_none());
    });
}

fn begin_uninstall(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.click("uninstall-app", cx);
        window.render_frame(cx);
    });
}

fn run_uninstall(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.click("uninstall-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

fn open_cleanup_confirm(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| window.click("clean-leftovers", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

fn open_cleanup_leftovers_workspace(cx: &mut gpui_kit::VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
}

fn open_scan_from_cleanup_page(cx: &mut gpui_kit::VisualTestContext) {
    open_cleanup_leftovers_workspace(cx);
    cx.update(|window, cx| {
        if window.try_find("scan-target-input").is_none() {
            window.click("cleanup-exact-toggle", cx);
            window.render_frame(cx);
        }
        window.click("scan-target-input", cx);
        window.render_frame(cx);
    });
}

fn assert_cleanup_controls_visible(
    window: &impl gpui_kit::test::TestWindowExt,
    ids: &[&str],
    scale: f32,
) {
    let page = window.find("cleanup-page").bounds();
    assert!(page.origin.x >= px(0.) && page.origin.y >= px(0.));
    assert!(page.origin.x + page.size.width <= px(901.));
    assert!(page.origin.y + page.size.height <= px(561.));
    for id in ids {
        let control = window.find((*id).to_string()).bounds();
        assert!(
            control.size.width > px(0.) && control.size.height > px(0.),
            "{id} visible at {scale}"
        );
        assert!(
            control.origin.x >= page.origin.x
                && control.origin.y >= page.origin.y
                && control.origin.x + control.size.width
                    <= page.origin.x + page.size.width + px(1.)
                && control.origin.y + control.size.height
                    <= page.origin.y + page.size.height + px(1.),
            "{id} stays inside the cleanup page at {scale}: {control:?} vs {page:?}"
        );
    }
}

fn settle_scroll(cx: &mut gpui_kit::VisualTestContext) {
    for _ in 0..40 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });
    }
}

fn settle_cleanup_motion(cx: &mut gpui_kit::VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
}

fn reveal_leftover_items(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.scroll(
            "leftover-preview-list-frame",
            ScrollDelta::Pixels(point(px(0.), px(-260.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
}

fn submit_manual_scan(cx: &mut gpui_kit::VisualTestContext, target: &str) {
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.simulate_input(target);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

fn close_leftover_preview(cx: &mut gpui_kit::VisualTestContext) {
    cx.update(|window, cx| {
        window.click("leftover-done", cx);
        window.render_frame(cx);
    });
}

fn inline_review(view: &super::InventoryView) -> &super::CleanupLeftoverReview {
    view.cleanup_leftover_review
        .as_ref()
        .expect("expected inline cleanup leftover review")
}

fn expand_leftover_apps(
    view: &gpui_kit::Entity<InventoryView>,
    cx: &mut gpui_kit::VisualTestContext,
) {
    let preview = view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::Leftovers { view, .. }) => view.clone(),
        _ => inline_review(view).view.clone(),
    });
    preview.update(cx, |preview, cx| preview.expand_all_apps(cx));
    cx.update(|window, cx| window.render_frame(cx));
}

fn scan_global_calls(actions: &FakeActions) -> usize {
    actions
        .calls()
        .iter()
        .filter(|call| call.as_str() == "scan_global")
        .count()
}

fn scan_target_calls(actions: &FakeActions) -> Vec<String> {
    actions
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("scan_target:"))
        .collect()
}

#[gpui_kit::test]
fn uninstall_dialog_builds_plan_and_switches_mode(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::ZhCn,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    begin_uninstall(cx);
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::UninstallConfirm { app, mode, plan }) => {
            assert_eq!(app.id, "contoso");
            assert_eq!(*mode, UninstallMode::Silent);
            let plan = plan.as_ref().expect("plan");
            assert_eq!(plan.mode, UninstallMode::Silent);
            assert!(plan.requires_elevation);
        }
        _ => panic!("expected uninstall confirmation"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("uninstall-confirm").is_some());
        assert_eq!(
            window.find("uninstall-confirm").label(),
            Some("卸载并检查残留")
        );
        assert!(window.try_find("uninstall-guide-vendor").is_some());
        assert!(window.try_find("uninstall-guide-unis").is_some());
        assert!(window.try_find("uninstall-mode-interactive").is_some());
        assert!(window.try_find("uninstall-mode-silent").is_some());
    });

    cx.update(|window, cx| {
        window.click("uninstall-mode-interactive", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::UninstallConfirm { mode, plan, .. }) => {
            assert_eq!(*mode, UninstallMode::Interactive);
            assert_eq!(
                plan.as_ref().expect("plan").mode,
                UninstallMode::Interactive
            );
        }
        _ => panic!("expected uninstall confirmation"),
    });
    let calls: Vec<String> = actions
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("plan:"))
        .collect();
    assert_eq!(
        calls,
        vec![
            "plan:contoso:Silent".to_string(),
            "plan:contoso:Interactive".to_string()
        ]
    );
}

#[gpui_kit::test]
fn plan_error_keeps_dialog_open_and_blocks_execution(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_plan_error("the application has no usable uninstall command");
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    cx.update(|window, cx| {
        window.click("uninstall-confirm", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::UninstallConfirm { plan, .. }) => {
            assert!(plan.is_err());
        }
        _ => panic!("expected uninstall confirmation"),
    });
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call.starts_with("execute:"))
    );
}

#[gpui_kit::test]
fn scans_uninstalled_leftovers_from_cleanup_page(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(
            window.try_find("scan-uninstalled").is_none(),
            "leftover scanning lives on the Cleanup page, not the list toolbar"
        );
    });

    open_scan_from_cleanup_page(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
        assert!(view.modal.is_none());
    });
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-scan-card").is_some());
        assert!(window.try_find("scan-target-input").is_some());
        assert!(window.try_find("cleanup-scan-exact").is_some());
    });

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.scan_target_input
                .update(cx, |input, cx| input.focus(window, cx));
        });
        window.render_frame(cx);
        view.read_with(cx, |view, cx| {
            assert!(
                view.scan_target_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window),
                "exact-name input must own focus"
            );
        });
    });
    cx.simulate_input(" ");
    view.read_with(cx, |view, cx| {
        assert_eq!(view.scan_target_input.read(cx).value(), " ");
        assert!(view.tasks.active().is_none());
    });
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |view, _| {
        assert!(
            view.scan_target_error.is_some(),
            "empty exact-name input must surface a validation error"
        );
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-scan-error").is_some());
    });
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call.starts_with("scan_target:"))
    );

    cx.simulate_input("Contoso");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| match &view.cleanup_leftover_review {
        Some(review) => {
            let preview = &review.view;
            assert_eq!(review.app_name, "Contoso");
            assert!(!review.reboot_required);
            assert!(matches!(review.cleanup, CleanupState::Idle));
            assert_eq!(preview.read(cx).session().summary().selected_count, 2);
        }
        _ => panic!("expected manual leftover preview"),
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.starts_with("scan_target:"))
            .cloned()
            .collect::<Vec<_>>(),
        vec!["scan_target:Contoso".to_string()]
    );
}

#[gpui_kit::test]
fn exact_name_scan_is_collapsed_until_requested_or_ctrl_f(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_cleanup_leftovers_workspace(cx);
    cx.update(|window, _| {
        assert!(window.try_find("scan-global").is_some());
        assert!(window.try_find("cleanup-exact-toggle").is_some());
        assert!(
            window.try_find("scan-target-input").is_none(),
            "the exact-name field stays collapsed until requested"
        );
        assert!(window.try_find("cleanup-scan-exact").is_none());
    });

    cx.update(|window, cx| {
        window.click("cleanup-exact-toggle", cx);
        window.render_frame(cx);
        assert!(window.try_find("scan-target-input").is_some());
        assert!(window.try_find("cleanup-scan-exact").is_some());
        assert_eq!(window.find("cleanup-exact-toggle").label(), Some("Hide"));
        let view = view.read(cx);
        assert!(view.cleanup_exact_scan_open);
        assert!(
            view.scan_target_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.update(|window, cx| {
        window.click("cleanup-exact-toggle", cx);
        window.render_frame(cx);
        assert!(window.try_find("scan-target-input").is_none());
        assert_eq!(
            window.find("cleanup-exact-toggle").label(),
            Some("Exact-name scan")
        );
    });

    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let view = view.read(cx);
        assert!(view.cleanup_exact_scan_open);
        assert!(window.try_find("scan-target-input").is_some());
        assert!(
            view.scan_target_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("cleanup-scan-error").is_some());
    });
    cx.update(|window, cx| {
        window.click("cleanup-exact-toggle", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(!view.cleanup_exact_scan_open);
        assert!(view.scan_target_error.is_none());
    });
}

#[gpui_kit::test]
fn manual_leftover_scan_failure_stays_in_the_workspace_with_retry(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Err("Contoso registry access failed".to_string()));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.simulate_input("Contoso");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none(), "a failed scan stays in the workspace");
        let outcome = view.tasks.outcome().expect("scan failure outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(outcome.title, "Could not scan for leftovers");
        assert!(outcome.body.contains("Contoso registry access failed"));
        assert_eq!(
            outcome.action,
            Some(TaskOutcomeAction::RetryScan(ScanRetry::Target(
                "Contoso".to_string()
            )))
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-outcome").is_some());
        assert!(window.try_find("task-outcome-retry").is_some());
        assert!(window.try_find("task-outcome-dismiss").is_some());
    });
}

#[gpui_kit::test]
fn cleanup_scan_card_puts_global_scan_first_and_keeps_exact_name_secondary(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, _| {
        let global = window.find("scan-global").bounds();
        let exact = window.find("cleanup-scan-exact-section").bounds();
        let input = window.find("scan-target-input").bounds();
        assert_eq!(window.find("scan-global").label(), Some("Scan this PC"));
        assert_eq!(
            window.find("cleanup-scan-exact").label(),
            Some("Scan by exact name")
        );
        assert!(
            global.origin.y + global.size.height <= exact.origin.y,
            "global scan card must come before the exact-name section: {global:?} vs {exact:?}"
        );
        assert!(
            input.origin.y >= exact.origin.y,
            "the exact-name input belongs to the secondary section"
        );
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn cancelled_global_scan_reports_its_phase_and_offers_retry_without_caching(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::ScanningFiles,
    )));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(
            view.modal.is_none(),
            "a cancelled scan is reported in the workspace, not another dialog"
        );
        assert!(view.leftover_cache.global.is_none());
        let outcome = view.tasks.outcome().expect("cancel outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "Scan cancelled");
        assert!(
            outcome.body.contains("Checking files and shortcuts"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("No results were saved"),
            "{}",
            outcome.body
        );
        assert_eq!(
            outcome.action,
            Some(TaskOutcomeAction::RetryScan(ScanRetry::Global))
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-outcome").is_some());
        assert!(window.try_find("task-outcome-retry").is_some());
    });
    assert_eq!(scan_global_calls(&actions), 1);
    assert!(!actions.calls().iter().any(|call| call == "clean"));
    cx.update(|window, cx| {
        window.click("task-outcome-retry", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        scan_global_calls(&actions),
        2,
        "retrying from the outcome starts the same scan again"
    );
}

#[gpui_kit::test]
fn cancelled_exact_name_scan_keeps_the_target_for_retry(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::SearchingRegistry,
    )));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.simulate_input("Contoso");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(view.leftover_cache.targets.is_empty());
        let outcome = view.tasks.outcome().expect("cancel outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "Scan cancelled");
        assert!(
            outcome.body.contains("Looking for registry matches"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("No results were saved"),
            "{}",
            outcome.body
        );
        assert_eq!(
            outcome.action,
            Some(TaskOutcomeAction::RetryScan(ScanRetry::Target(
                "Contoso".to_string()
            )))
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-outcome-retry").is_some());
    });
    assert_eq!(
        scan_target_calls(&actions),
        vec!["scan_target:Contoso".to_string()]
    );
    assert!(!actions.calls().iter().any(|call| call == "clean"));

    cx.update(|window, cx| {
        window.click("task-outcome-retry", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(
        scan_target_calls(&actions),
        vec![
            "scan_target:Contoso".to_string(),
            "scan_target:Contoso".to_string()
        ]
    );
}

#[gpui_kit::test]
fn task_dock_tracks_scan_phase_and_cancels_without_losing_the_task(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let start = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let start = view.tasks.start(
                "Scanning this PC for leftovers…".to_string(),
                TaskStage::Scan(LeftoverScanProgress::default()),
            );
            cx.notify();
            start
        })
    });
    let id = start.id;
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_some());
        assert!(window.try_find("scan-progress").is_some());
        assert!(window.try_find("scan-progress-stage").is_some());
        assert!(window.try_find("scan-progress-bar").is_some());
        assert!(window.try_find("scan-progress-cancel").is_some());
        assert!(window.try_find("scan-progress-units").is_none());
        assert!(
            window.try_find("scan-progress-location").is_none(),
            "the checked path stays folded into details"
        );
        assert!(window.try_find("task-details").is_none());
    });
    let progress = LeftoverScanProgress {
        phase: LeftoverScanPhase::ScanningFiles,
        phase_index: 2,
        phase_count: 5,
        completed_units: 1,
        total_units: 3,
        entries_examined: 128,
        candidates_found: 4,
        current_location: Some(r"C:\Program Files\Contoso".to_string()),
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_scan_progress(id, progress.clone(), cx);
        });
    });
    view.read_with(cx, |view, _| {
        let task = view.tasks.active().expect("scan task");
        assert!(!task.is_cancelling());
        assert_eq!(task.stage(), &TaskStage::Scan(progress.clone()));
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("scan-progress-units").is_some());
        assert!(window.try_find("scan-progress-entries").is_some());
        assert!(window.try_find("scan-progress-candidates").is_some());
        assert!(window.try_find("scan-progress-location").is_none());
    });

    cx.update(|window, cx| {
        window.click("task-details-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-details").is_some());
        assert!(window.try_find("task-detail-phase").is_some());
        assert!(window.try_find("scan-progress-location").is_some());
    });

    cx.update(|window, cx| {
        window.click("scan-progress-cancel", cx);
        window.render_frame(cx);
    });
    assert!(start.cancel.load(Ordering::SeqCst));
    cx.update(|window, _| {
        assert!(window.try_find("scan-progress-cancelling").is_some());
        assert_eq!(
            window.find("scan-progress-cancel").label(),
            Some("Cancelling…")
        );
        assert_eq!(window.find("scan-progress-cancel").disabled(), Some(true));
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().expect("task").is_cancelling());
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_scan_progress(id, LeftoverScanProgress::default(), cx);
        });
    });
    view.read_with(cx, |view, _| {
        let task = view.tasks.active().expect("task");
        assert!(task.is_cancelling());
        assert_eq!(task.stage(), &TaskStage::Scan(progress.clone()));
    });

    // Escape hides the task view; the task keeps running and stays reachable.
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().is_some());
        assert!(view.tasks.strip_visible());
        assert!(view.tasks.outcome().is_none());
        assert!(start.cancel.load(Ordering::SeqCst));
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-strip").is_some());
        assert!(window.try_find("task-dock").is_none());
        assert!(window.find("task-strip-summary").bounds().size.width > px(0.));
    });

    cx.update(|window, cx| {
        window.click("task-strip-view", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.dock_visible());
        assert_eq!(
            view.tasks.active().map(|task| task.stage()),
            Some(&TaskStage::Scan(progress))
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("scan-progress-stage").is_some());
        assert!(window.try_find("scan-progress-cancelling").is_some());
    });
}

#[gpui_kit::test]
fn task_dock_fits_at_supported_scales_and_both_languages(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let progress = LeftoverScanProgress {
        phase: LeftoverScanPhase::ScanningFiles,
        phase_index: 2,
        phase_count: 5,
        completed_units: 1,
        total_units: 4,
        entries_examined: 21_000,
        candidates_found: 340,
        current_location: Some(
            r"C:\Users\Contoso\AppData\Local\Programs\OldApp\resources\locales\en-US\messages.json"
                .to_string(),
        ),
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tasks.start(
                "Scanning this PC for leftovers…".to_string(),
                TaskStage::Scan(progress.clone()),
            );
            view.tasks.toggle_details();
            cx.notify();
        });
    });
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let dock = window.find("task-dock").bounds();
            let cancel = window.find("scan-progress-cancel").bounds();
            let bar = window.find("scan-progress-bar").bounds();
            let toggle = window.find("task-details-toggle").bounds();
            assert!(dock.origin.x >= px(0.) && dock.origin.y >= px(0.));
            assert!(
                dock.origin.x + dock.size.width <= px(901.),
                "task dock overflows horizontally at {scale}"
            );
            assert!(
                dock.origin.y + dock.size.height <= px(561.),
                "task dock overflows vertically at {scale}"
            );
            assert!(
                cancel.size.width > px(0.),
                "task cancel button visible at {scale}"
            );
            assert!(cancel.origin.x + cancel.size.width <= px(901.));
            assert!(cancel.origin.y + cancel.size.height <= px(561.));
            assert!(bar.size.width > px(0.), "progress bar visible at {scale}");
            assert!(
                toggle.size.width > px(0.),
                "details disclosure visible at {scale}"
            );
        });
    }

    // The dock localizes and follows theme changes while the task keeps its context.
    cx.update(|window, cx| {
        window.click("language-toggle", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
    cx.update(|window, _| {
        assert_eq!(
            window.find("scan-progress-cancel").label(),
            Some("取消扫描")
        );
        assert_eq!(window.find("task-hide").label(), Some("隐藏"));
        assert!(window.try_find("task-dock").is_some());
    });
    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.tasks.active().map(|task| task.stage()),
            Some(&TaskStage::Scan(progress))
        );
    });
}

#[gpui_kit::test]
fn cancelled_leftover_rescan_keeps_previous_results_and_selection(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.render_frame(cx);
    });
    actions.push_scan_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::ScanningRegistry,
    )));
    cx.update(|window, cx| {
        window.click("leftover-rescan", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.tasks.active().map(|task| task.stage()),
            Some(TaskStage::Scan(_))
        ));
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers {
            view: preview,
            cleanup: CleanupState::ScanCancelled(phase),
            ..
        }) => {
            assert_eq!(*phase, LeftoverScanPhase::ScanningRegistry);
            let session = preview.read(cx).session();
            assert_eq!(session.preview().counts().needs_review, 1);
            assert_eq!(session.preview().counts().safe_to_clean, 2);
            assert_eq!(session.summary().selected_count, 1);
        }
        _ => panic!("expected cancelled rescan to keep previous preview"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-scan-cancelled").is_some());
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "scan:contoso:baseline")
            .count(),
        2
    );
    assert!(!calls.iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn cancelled_cleanup_rescan_keeps_preview_without_confirming_cleanup(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    reveal_leftover_items(cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.click("leftover-item-1", cx);
        window.render_frame(cx);
    });
    close_leftover_preview(cx);
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    reveal_leftover_items(cx);
    actions.push_verify_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::SearchingRegistry,
    )));
    cx.update(|window, cx| {
        window.click("clean-leftovers", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.tasks.active().map(|task| task.stage()),
            Some(TaskStage::Scan(_))
        ));
        assert!(
            view.modal.is_none(),
            "progress runs in the workspace instead of covering the preview"
        );
        assert!(view.detached_review.is_some());
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        let CleanupState::ScanCancelled(phase) = &review.cleanup else {
            panic!("expected cancelled cleanup verify to return to preview");
        };
        assert_eq!(*phase, LeftoverScanPhase::SearchingRegistry);
        assert_eq!(review.view.read(cx).session().summary().selected_count, 2);
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-scan-cancelled").is_some());
        assert!(window.try_find("leftover-cleanup-confirm").is_none());
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "verify_selected")
            .count(),
        1
    );
    assert_eq!(scan_global_calls(&actions), 1);
    assert!(
        !calls
            .iter()
            .any(|call| call == "clean" || call == "clean_permanent")
    );
    assert!(actions.cleaned_targets().is_empty());
}

#[gpui_kit::test]
fn cancelled_global_rescan_keeps_cached_results(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.render_frame(cx);
    });
    assert_eq!(scan_global_calls(&actions), 1);

    actions.push_scan_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::ScanningFiles,
    )));
    cx.update(|window, cx| {
        window.click("leftover-rescan", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(scan_global_calls(&actions), 2);
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        let CleanupState::ScanCancelled(phase) = &review.cleanup else {
            panic!("expected cancelled global rescan to keep previous preview");
        };
        assert_eq!(*phase, LeftoverScanPhase::ScanningFiles);
        assert!(matches!(review.rescan, LeftoverRescan::Global));
        let session = review.view.read(cx).session();
        assert_eq!(session.preview().counts().needs_review, 2);
        assert_eq!(session.summary().selected_count, 1);
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-scan-cancelled").is_some());
    });
    close_leftover_preview(cx);

    open_scan_from_cleanup_page(cx);
    cx.update(|window, _| {
        assert_eq!(
            window.find("scan-global").label(),
            Some("View last results")
        );
    });
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(
        scan_global_calls(&actions),
        2,
        "a cancelled rescan must not invalidate the cached global results"
    );
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert!(matches!(review.cleanup, CleanupState::Idle));
        assert_eq!(
            review
                .view
                .read(cx)
                .session()
                .preview()
                .counts()
                .needs_review,
            2
        );
    });
}

#[gpui_kit::test]
fn cancelled_post_uninstall_scan_shows_info_notice(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_action_result(Err(ScanActionError::Cancelled(
        LeftoverScanPhase::SearchingRegistry,
    )));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::sequence([
            Ok(fixture_apps()),
            Ok(Vec::new()),
            Ok(Vec::new()),
            Ok(Vec::new()),
        ]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("post-uninstall scan outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "Leftover scan cancelled");
        assert!(outcome.body.contains("Contoso Editor"), "{}", outcome.body);
        assert!(
            outcome.body.contains("Looking for registry matches"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
    assert!(!actions.calls().iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn manual_leftover_scan_opens_cleanup_confirm_without_redundant_rescan(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.simulate_input("Contoso");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "scan_target:Contoso")
            .count(),
        1,
        "clicking clean on a fresh manual scan must not run a redundant full rescan"
    );
    assert!(
        !calls.iter().any(|call| call == "verify_selected"),
        "a fresh manual scan transitions directly to confirmation"
    );
    assert!(!calls.iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn manual_leftover_scan_runs_fresh_and_preserves_review_selection(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "Contoso");
    assert_eq!(
        scan_target_calls(&actions),
        vec!["scan_target:Contoso".to_string()]
    );
    cx.update(|window, cx| {
        assert_eq!(window.find("scan-global").label(), Some("Scan this PC"));
        window.click("leftover-clear-selection", cx);
        window.render_frame(cx);
    });
    let review_id = view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(review.view.read(cx).session().summary().selected_count, 0);
        review.view.entity_id()
    });
    close_leftover_preview(cx);

    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "  contoso  ");
    assert_eq!(
        scan_target_calls(&actions),
        vec![
            "scan_target:Contoso".to_string(),
            "scan_target:contoso".to_string(),
        ],
        "explicitly clicking scan by exact name must always run a fresh backend scan"
    );
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(review.app_name, "contoso");
        assert_eq!(review.view.entity_id(), review_id);
        assert_eq!(
            review.view.read(cx).session().summary().selected_count,
            0,
            "re-running a scan for a parked target still preserves the user's selection"
        );
    });

    actions.push_scan_result(Ok(leftover_session_filtered(|target| {
        matches!(target, LeftoverTarget::RegistryKey(_))
    })));
    cx.update(|window, cx| {
        window.click("leftover-rescan", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(
        scan_target_calls(&actions),
        vec![
            "scan_target:Contoso".to_string(),
            "scan_target:contoso".to_string(),
            "scan_target:contoso".to_string(),
        ]
    );
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        let session = review.view.read(cx).session();
        assert_eq!(session.preview().counts().total(), 1);
        assert_eq!(
            session.summary().selected_count,
            0,
            "an explicit rescan keeps both selected and cleared choices"
        );
    });
    close_leftover_preview(cx);

    actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "EmptyApp");
    view.read_with(cx, |view, _| {
        assert!(
            !view.leftover_cache.targets.contains_key("emptyapp"),
            "empty scan results must never be cached"
        );
    });
    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "Fabrikam Viewer");
    assert_eq!(
        scan_target_calls(&actions),
        vec![
            "scan_target:Contoso".to_string(),
            "scan_target:contoso".to_string(),
            "scan_target:contoso".to_string(),
            "scan_target:EmptyApp".to_string(),
            "scan_target:Fabrikam Viewer".to_string(),
        ]
    );
}

#[gpui_kit::test]
fn successful_cleanup_invalidates_cached_leftover_scans(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "Contoso");
    assert_eq!(scan_target_calls(&actions).len(), 1);

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    assert_eq!(
        scan_target_calls(&actions).len(),
        1,
        "fresh manual scan goes straight to confirmation without rescanning"
    );

    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Leftovers cleaned");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
    });
    cx.update(|window, cx| {
        window.click("task-outcome-dismiss", cx);
        window.render_frame(cx);
    });

    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "Contoso");
    assert_eq!(
        scan_target_calls(&actions).len(),
        2,
        "a successful cleanup clears cached scan results"
    );
    view.read_with(cx, |view, _| {
        assert!(view.cleanup_leftover_review.is_some());
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn global_leftover_scan_shows_review_only_preview(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_cleanup_leftovers_workspace(cx);
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-scan-card").is_some());
        assert!(window.try_find("scan-global").is_some());
        assert!(window.try_find("cleanup-exact-toggle").is_some());
        assert!(window.try_find("scan-target-input").is_none());
    });
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(review.app_name, "This PC");
        assert!(!review.reboot_required);
        assert!(matches!(review.rescan, LeftoverRescan::Global));
        assert!(matches!(review.cleanup, CleanupState::Idle));
        let session = review.view.read(cx).session();
        let counts = session.preview().counts();
        assert_eq!(counts.safe_to_clean, 0);
        assert_eq!(counts.needs_review, 2);
        assert_eq!(counts.protected, 0);
        assert_eq!(session.summary().selected_count, 0);
    });
    cx.update(|window, _| {
        assert!(
            window.try_find("leftover-global-notice").is_none(),
            "the verbose global scan basis notice is gone"
        );
        assert!(window.try_find("scan-target-input").is_none());
        assert_eq!(window.find("scan-global").label(), Some("Rescan this PC"));
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "scan_global")
            .count(),
        1
    );
}

#[gpui_kit::test]
fn global_leftover_scan_failure_shows_notice(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Err("Contoso discovery failed".to_string()));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("global scan failure outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(outcome.title, "Could not scan for leftovers");
        assert!(
            outcome.body.contains("Contoso discovery failed"),
            "{}",
            outcome.body
        );
        assert_eq!(
            outcome.action,
            Some(TaskOutcomeAction::RetryScan(ScanRetry::Global))
        );
    });
}

#[gpui_kit::test]
fn global_leftover_scan_verifies_selected_items_when_reopened_from_cache(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.click("leftover-item-1", cx);
        window.render_frame(cx);
    });
    // Close and reopen via "View last results" so the review comes from cache.
    close_leftover_preview(cx);
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert!(matches!(review.rescan, LeftoverRescan::Global));
        assert_eq!(review.freshness, ReviewFreshness::CachedOrStale);
        assert_eq!(review.view.read(cx).session().summary().selected_count, 2);
    });

    let kept = PathBuf::from(r"C:\Users\Contoso\AppData\Local\OldApp");
    actions.push_verify_result(Ok(global_leftover_session_filtered(
        |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &kept),
    )));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::CleanupConfirm {
            view: preview,
            rescan,
            ..
        }) => {
            assert!(matches!(rescan, LeftoverRescan::Global));
            let session = preview.read(cx).session();
            assert_eq!(session.summary().selected_count, 1);
            assert_eq!(
                session.selected_targets(),
                vec![LeftoverTarget::FileSystem(kept.clone())]
            );
        }
        _ => panic!("expected cleanup confirmation"),
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "scan_global")
            .count(),
        1,
        "cached global cleanup verifies selected items instead of re-running a full global scan"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "verify_selected")
            .count(),
        1
    );
    assert!(!calls.iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn global_leftover_scan_uses_localized_scope(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::ZhCn);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(inline_review(view).app_name, "本机");
    });
}

#[gpui_kit::test]
fn global_leftover_scan_reuses_cache_until_rescan(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(scan_global_calls(&actions), 1);
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(review.view.read(cx).session().summary().selected_count, 1);
    });
    close_leftover_preview(cx);
    view.read_with(cx, |view, _| assert!(view.modal.is_none()));

    open_scan_from_cleanup_page(cx);
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-scan-card").is_some());
        assert_eq!(
            window.find("scan-global").label(),
            Some("View last results")
        );
    });
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(
        scan_global_calls(&actions),
        1,
        "reopening a cached global scan must not rescan"
    );
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(
            review.view.read(cx).session().summary().selected_count,
            1,
            "the cached review keeps the user's selection"
        );
        assert_eq!(
            review
                .view
                .read(cx)
                .session()
                .preview()
                .counts()
                .needs_review,
            2
        );
    });

    let kept = PathBuf::from(r"C:\Program Files\OldApp");
    actions.push_scan_result(Ok(global_leftover_session_filtered(
        |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &kept),
    )));
    cx.update(|window, cx| {
        window.click("leftover-rescan", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(scan_global_calls(&actions), 2);
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert!(matches!(review.cleanup, CleanupState::Idle));
        let session = review.view.read(cx).session();
        assert_eq!(session.preview().counts().needs_review, 1);
        assert_eq!(
            session.summary().selected_count,
            1,
            "explicit rescan keeps the user's choice for surviving items"
        );
    });

    actions.push_scan_result(Err("Contoso discovery failed".to_string()));
    cx.update(|window, cx| {
        window.click("leftover-rescan", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(scan_global_calls(&actions), 3);
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        let CleanupState::RefreshFailed(error) = &review.cleanup else {
            panic!("expected rescan failure to keep previous results");
        };
        assert!(error.contains("Contoso discovery failed"));
        let session = review.view.read(cx).session();
        assert_eq!(session.preview().counts().needs_review, 1);
        assert_eq!(session.summary().selected_count, 1);
    });
    cx.update(|window, _| assert!(window.try_find("leftover-refresh-error").is_some()));
    close_leftover_preview(cx);

    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(scan_global_calls(&actions), 3);
    view.read_with(cx, |view, cx| {
        let review = inline_review(view);
        assert_eq!(
            review
                .view
                .read(cx)
                .session()
                .preview()
                .counts()
                .needs_review,
            1
        );
    });
}

#[gpui_kit::test]
fn uninstall_flow_scans_and_cleans_only_after_confirmation(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::sequence([
            Ok(fixture_apps()),
            Ok(Vec::new()),
            Ok(Vec::new()),
            Ok(Vec::new()),
        ]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);

    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers {
            view: preview,
            app_name,
            reboot_required,
            cleanup,
            ..
        }) => {
            assert_eq!(app_name, "Contoso Editor");
            assert!(!reboot_required);
            assert!(matches!(cleanup, CleanupState::Idle));
            assert_eq!(preview.read(cx).session().summary().selected_count, 2);
        }
        _ => panic!("expected leftovers preview"),
    });
    cx.update(|window, _| {
        assert!(
            window.try_find("leftover-after-uninstall-guide").is_some(),
            "the guided flow keeps its uninstall context in the cleanup review"
        );
    });
    let calls = actions.calls();
    let baseline_index = calls
        .iter()
        .position(|call| call == "baseline:contoso")
        .expect("baseline captured");
    let execute_index = calls
        .iter()
        .position(|call| call == "execute:contoso")
        .expect("uninstall executed");
    let scan_index = calls
        .iter()
        .position(|call| call == "scan:contoso:baseline")
        .expect("after-uninstall scan uses the baseline");
    assert!(baseline_index < execute_index);
    assert!(execute_index < scan_index);
    assert!(!calls.contains(&"clean".to_string()));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    assert!(!actions.calls().contains(&"clean".to_string()));
    cx.update(|window, _| {
        assert!(window.try_find("leftover-cleanup-confirm").is_some());
        assert!(window.try_find("leftover-cleanup-back").is_some());
    });

    cx.update(|window, cx| {
        window.click("leftover-cleanup-back", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
    });
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Leftovers cleaned");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "clean")
            .count(),
        1
    );
}

#[gpui_kit::test]
fn uninstall_receipt_reports_verification_and_quarantine(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_verification(UninstallVerification {
        state: RemovalState::StillPresent,
        registration_present: Some(true),
        installation_present: Some(true),
    });
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::sequence([
            Ok(fixture_apps()),
            Ok(Vec::new()),
            Ok(Vec::new()),
            Ok(Vec::new()),
        ]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);

    view.read_with(cx, |view, _| {
        let receipt = view
            .uninstall_receipt
            .as_ref()
            .expect("receipt after the vendor uninstaller exits");
        assert_eq!(receipt.verification.state, RemovalState::StillPresent);
        assert_eq!(receipt.verification.registration_present, Some(true));
        assert_eq!(receipt.verification.installation_present, Some(true));
        assert!(receipt.cleanup.backup_id.is_none());
    });
    let calls = actions.calls();
    let execute = calls
        .iter()
        .position(|call| call == "execute:contoso")
        .expect("execute");
    let verify = calls
        .iter()
        .position(|call| call == "verify:contoso")
        .expect("verify after exit");
    let scan = calls
        .iter()
        .position(|call| call == "scan:contoso:baseline")
        .expect("scan");
    assert!(execute < verify && verify < scan);
    cx.update(|window, _| {
        assert!(window.try_find("leftover-uninstall-receipt").is_some());
    });

    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    let expected_backup = cleanup_manifest();
    view.read_with(cx, |view, _| {
        let receipt = view
            .tasks
            .outcome()
            .and_then(|outcome| outcome.receipt.as_ref())
            .expect("cleanup outcome keeps the receipt");
        assert_eq!(
            receipt.cleanup.backup_id.as_deref(),
            Some(expected_backup.id.as_str())
        );
        assert_eq!(
            receipt.cleanup.quarantined_targets,
            expected_backup.entries.len()
        );
        assert!(receipt.cleanup.permanent_deleted_targets == 0);
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-outcome-receipt").is_some());
    });
}

#[gpui_kit::test]
fn cleanup_can_delete_permanently_without_backup(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_outcome(Ok(CleanupOutcome::Deleted {
        deleted_targets: 2,
        skipped_targets: 1,
        blocked_targets: Vec::new(),
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        assert!(window.try_find("leftover-cleanup-backup").is_some());
        window.click("leftover-cleanup-backup", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::CleanupConfirm {
            mode: CleanupMode::Permanent,
            ..
        }) => {}
        _ => panic!("expected permanent cleanup confirmation"),
    });
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view
            .tasks
            .outcome()
            .expect("permanent cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Leftovers permanently deleted");
        assert!(
            outcome.body.contains("No backup was created"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("No longer present before cleanup: 1"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
    assert!(actions.calls().iter().any(|call| call == "clean_permanent"));
    assert!(!actions.calls().iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn cleanup_failure_returns_to_preview_with_error(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_result(Err("Contoso data is in use".to_string()));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup failure outcome");
        assert_eq!(outcome.tone, NoticeTone::Error);
        assert_eq!(outcome.title, "Could not clean leftovers");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
    });
    cx.update(|window, cx| {
        window.click("task-outcome-review", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers {
            cleanup: CleanupState::Failed(error),
            view: preview,
            ..
        }) => {
            assert_eq!(error, "Contoso data is in use");
            assert_eq!(preview.read(cx).session().summary().selected_count, 2);
        }
        _ => panic!("expected leftover preview with failure"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-cleanup-error").is_some());
    });
}

#[gpui_kit::test]
fn blocked_cleanup_marks_items_and_review_action_opens_them(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let blocked_targets = vec![
        TargetOccupancy {
            target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\OldApp")),
            state: OccupancyState::Occupied {
                processes: vec![OccupyingProcess {
                    process_id: 42,
                    start_time_ticks: 7,
                    app_name: "OldApp.exe".to_string(),
                    service_name: None,
                    kind: OccupierKind::MainWindow,
                    restartable: false,
                }],
                directory_in_use: false,
            },
        },
        TargetOccupancy {
            target: LeftoverTarget::FileSystem(PathBuf::from(
                r"C:\Users\Contoso\AppData\Local\OldApp",
            )),
            state: OccupancyState::Unknown {
                reason: OccupancyUnknownReason::AccessDenied,
            },
        },
    ];
    actions.set_clean_outcome(Ok(CleanupOutcome::Blocked { blocked_targets }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::ZhCn,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.click("leftover-item-1", cx);
        window.render_frame(cx);
    });
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        let outcome = view.tasks.outcome().expect("blocked cleanup outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
        assert_eq!(outcome.title, "所选残留暂无法清理");
        assert!(
            outcome
                .body
                .contains("没有清理任何项目：2 项被占用或无法确认"),
            "{}",
            outcome.body
        );
        assert!(view.cleanup_leftover_review.is_some());
    });
    cx.update(|window, cx| {
        window.click("task-outcome-review", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
        assert!(view.tasks.outcome().is_none());
        let review = inline_review(view);
        assert!(matches!(review.cleanup, CleanupState::Idle));
        assert_eq!(review.view.read(cx).session().summary().selected_count, 2);
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-preview").is_some());
        assert!(window.try_find("leftover-occupancy-marker-0").is_some());
        assert!(window.try_find("leftover-occupancy-marker-1").is_some());
    });
}

#[gpui_kit::test]
fn partial_cleanup_keeps_only_blocked_items_and_marks_them(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let blocked_target =
        LeftoverTarget::FileSystem(PathBuf::from(r"C:\Users\Contoso\AppData\Local\OldApp"));
    actions.set_clean_outcome(Ok(CleanupOutcome::Completed {
        manifest: cleanup_manifest(),
        skipped_targets: 0,
        blocked_targets: vec![TargetOccupancy {
            target: blocked_target.clone(),
            state: OccupancyState::Unknown {
                reason: OccupancyUnknownReason::AccessDenied,
            },
        }],
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-0", cx);
        window.click("leftover-item-1", cx);
        window.render_frame(cx);
    });
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        let outcome = view.tasks.outcome().expect("partial cleanup outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
        assert_eq!(outcome.title, "Partially cleaned leftovers");
        assert!(
            outcome
                .body
                .contains("Skipped 1 item(s) that are in use or could not be verified"),
            "{}",
            outcome.body
        );
        assert!(view.cleanup_leftover_review.is_some());
        let review = inline_review(view);
        assert!(matches!(review.cleanup, CleanupState::Idle));
        let session = review.view.read(cx).session();
        assert_eq!(session.preview().counts().total(), 1);
        assert_eq!(session.summary().selected_count, 1);
        assert_eq!(
            session.preview().items[0].target.sort_key(),
            blocked_target.sort_key()
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-occupancy-marker-0").is_some());
        assert!(window.try_find("leftover-occupancy-marker-1").is_none());
    });
}

#[gpui_kit::test]
fn cleanup_reports_nothing_to_do_when_targets_already_disappeared(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_outcome(Ok(CleanupOutcome::NothingToDo));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("nothing-to-clean outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "No leftovers to clean");
        assert!(
            outcome.body.contains("already have been removed"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("no backup was created"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "clean")
            .count(),
        1
    );
}

#[gpui_kit::test]
fn cleanup_rescan_drops_vanished_leftovers_and_preserves_choices(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    expand_leftover_apps(&view, cx);
    cx.update(|window, cx| {
        window.click("leftover-item-2", cx);
        window.render_frame(cx);
    });
    // Mark the review stale (as after being parked over the staleness threshold).
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                *freshness = ReviewFreshness::CachedOrStale;
            }
        });
    });
    view.read_with(cx, |view, cx| {
        let Some(Modal::Leftovers { view: preview, .. }) = &view.modal else {
            panic!("expected leftovers preview");
        };
        assert_eq!(preview.read(cx).session().summary().selected_count, 3);
    });

    let install_folder = PathBuf::from(r"C:\Program Files\Contoso");
    let review_folder = PathBuf::from(r"C:\Users\Contoso\AppData\Local\Contoso");
    actions.push_verify_result(Ok(leftover_session_filtered(
        |target| !matches!(target, LeftoverTarget::FileSystem(path) if path == &install_folder),
    )));

    open_cleanup_confirm(cx);
    let expected = view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::CleanupConfirm {
            view: preview, ..
        }) => {
            let session = preview.read(cx).session();
            assert_eq!(session.summary().selected_count, 2);
            let selected = session.selected_targets();
            assert!(
                selected
                    .iter()
                    .any(|target| matches!(target, LeftoverTarget::RegistryKey(_)))
            );
            assert!(selected.iter().any(
                |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &review_folder)
            ));
            assert!(!selected.iter().any(
                |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &install_folder)
            ));
            selected
        }
        _ => panic!("expected cleanup confirmation"),
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "scan:contoso:baseline")
            .count(),
        1
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "verify_selected")
            .count(),
        1
    );
    assert!(!calls.iter().any(|call| call == "clean"));

    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(actions.cleaned_targets(), vec![expected]);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Leftovers cleaned");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        assert!(
            view.detached_review.is_none(),
            "cleaned items must not remain recoverable as a stale preview"
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_none());
        assert!(window.try_find("task-outcome-backups").is_some());
    });
    cx.update(|window, cx| {
        window.click("task-outcome-backups", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Backups { .. })));
        assert!(view.tasks.outcome().is_none());
    });
}

#[gpui_kit::test]
fn cleanup_rescan_reports_nothing_left_without_running_cleanup(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                *freshness = ReviewFreshness::CachedOrStale;
            }
        });
    });
    actions.push_verify_result(Ok(leftover_session_filtered(|_| false)));
    cx.update(|window, cx| {
        window.click("clean-leftovers", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.tasks.active().map(|task| task.stage()),
            Some(TaskStage::Scan(_))
        ));
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("no-leftovers outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "No leftovers to clean");
        assert!(
            outcome.body.contains("already have been removed"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "verify_selected")
            .count(),
        1
    );
    assert!(
        !calls
            .iter()
            .any(|call| call == "clean" || call == "clean_permanent")
    );
}

#[gpui_kit::test]
fn cleanup_rescan_failure_keeps_preview_and_allows_retry(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                *freshness = ReviewFreshness::CachedOrStale;
            }
        });
    });
    actions.push_verify_result(Err("Contoso registry is busy".to_string()));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers {
            cleanup: CleanupState::RescanFailed(error),
            view: preview,
            ..
        }) => {
            assert_eq!(error, "Contoso registry is busy");
            assert_eq!(preview.read(cx).session().summary().selected_count, 2);
        }
        _ => panic!("expected leftovers preview with rescan error"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-rescan-error").is_some());
        assert!(window.try_find("leftover-cleanup-error").is_none());
    });
    assert!(!actions.calls().iter().any(|call| call == "clean"));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
}

#[gpui_kit::test]
fn cleanup_rescan_returns_to_preview_when_only_protected_items_remain(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            if let Some(Modal::Leftovers { freshness, .. }) = &mut view.modal {
                *freshness = ReviewFreshness::CachedOrStale;
            }
        });
    });
    let protected = PathBuf::from(r"C:\Program Files\Contoso\link");
    actions.push_verify_result(Ok(leftover_session_filtered(
        |target| matches!(target, LeftoverTarget::FileSystem(path) if path == &protected),
    )));

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers {
            cleanup,
            view: preview,
            ..
        }) => {
            assert!(matches!(cleanup, CleanupState::Idle));
            let session = preview.read(cx).session();
            assert_eq!(session.summary().selected_count, 0);
            let counts = session.preview().counts();
            assert_eq!(counts.total(), 1);
            assert_eq!(counts.protected, 1);
        }
        _ => panic!("expected refreshed leftovers preview"),
    });
    let calls = actions.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "verify_selected")
            .count(),
        1
    );
    assert!(!calls.iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn cleanup_success_mentions_targets_that_already_disappeared(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_outcome(Ok(CleanupOutcome::Completed {
        manifest: cleanup_manifest(),
        skipped_targets: 1,
        blocked_targets: Vec::new(),
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        let outcome = view.tasks.outcome().expect("cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert!(
            outcome.body.contains("No longer present before cleanup: 1"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("backup 1700000000-contoso"),
            "{}",
            outcome.body
        );
    });
}

#[test]
fn cleanup_cancelled_messages_explain_progress_and_rollback() {
    let nothing_moved = CleanupCancellation {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: 3,
        rolled_back: true,
        mode: CleanupMode::Backup,
    };
    let rolled_back = CleanupCancellation {
        phase: CleanupPhase::Capturing,
        completed_targets: 1,
        total_targets: 3,
        rolled_back: true,
        mode: CleanupMode::Backup,
    };
    let incomplete = CleanupCancellation {
        phase: CleanupPhase::Capturing,
        completed_targets: 2,
        total_targets: 3,
        rolled_back: false,
        mode: CleanupMode::Backup,
    };
    let permanent_nothing = CleanupCancellation {
        phase: CleanupPhase::Deleting,
        completed_targets: 0,
        total_targets: 3,
        rolled_back: true,
        mode: CleanupMode::Permanent,
    };
    let permanent_partial = CleanupCancellation {
        phase: CleanupPhase::Deleting,
        completed_targets: 1,
        total_targets: 3,
        rolled_back: false,
        mode: CleanupMode::Permanent,
    };

    let en = Locale::En.strings();
    assert_eq!(
        cleanup_cancelled_message(&nothing_moved, en),
        en.leftover_cleanup_cancelled_nothing_moved
    );
    let message = cleanup_cancelled_message(&rolled_back, en);
    assert!(message.contains("1 of 3"), "{message}");
    let message = cleanup_cancelled_message(&incomplete, en);
    assert!(message.contains("2 of 3"), "{message}");
    assert!(message.contains(".staging-*"), "{message}");
    assert_eq!(
        cleanup_cancelled_message(&permanent_nothing, en),
        en.leftover_cleanup_cancelled_permanent_nothing
    );
    let message = cleanup_cancelled_message(&permanent_partial, en);
    assert!(message.contains("permanently deleting 1 of 3"), "{message}");
    assert!(message.contains("cannot be restored"), "{message}");

    let zh = Locale::ZhCn.strings();
    assert_eq!(
        cleanup_cancelled_message(&nothing_moved, zh),
        zh.leftover_cleanup_cancelled_nothing_moved
    );
    let message = cleanup_cancelled_message(&rolled_back, zh);
    assert!(message.contains("1 / 3"), "{message}");
    let message = cleanup_cancelled_message(&incomplete, zh);
    assert!(message.contains("2 / 3"), "{message}");
    assert_eq!(
        cleanup_cancelled_message(&permanent_nothing, zh),
        zh.leftover_cleanup_cancelled_permanent_nothing
    );
    let message = cleanup_cancelled_message(&permanent_partial, zh);
    assert!(message.contains("永久删除 1 / 3"), "{message}");
    assert!(message.contains("无法还原"), "{message}");
}

#[gpui_kit::test]
fn cleanup_task_dock_tracks_stage_and_survives_hiding(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    let start = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let start = view.tasks.start(
                "Backing up and cleaning leftovers…".to_string(),
                TaskStage::Cleanup {
                    progress: CleanupProgress {
                        phase: CleanupPhase::CheckingOccupancy,
                        completed_targets: 0,
                        total_targets: 2,
                    },
                    mode: CleanupMode::Backup,
                },
            );
            cx.notify();
            start
        })
    });
    let id = start.id;
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_some());
        assert!(window.try_find("cleanup-progress").is_some());
        assert!(window.try_find("cleanup-progress-stage").is_some());
        assert!(window.try_find("cleanup-progress-cancel").is_some());
        assert!(window.try_find("cleanup-progress-count").is_none());
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_cleanup_progress(
                id,
                CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 1,
                    total_targets: 2,
                },
                cx,
            );
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-progress-count").is_some());
    });
    cx.update(|window, cx| {
        window.click("cleanup-progress-cancel", cx);
        window.render_frame(cx);
    });
    assert!(start.cancel.load(Ordering::SeqCst));
    view.read_with(cx, |view, _| {
        let task = view.tasks.active().expect("cleanup task");
        assert!(task.is_cancelling());
        assert_eq!(
            task.stage(),
            &TaskStage::Cleanup {
                progress: CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 1,
                    total_targets: 2,
                },
                mode: CleanupMode::Backup,
            }
        );
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_cleanup_progress(
                id,
                CleanupProgress {
                    phase: CleanupPhase::Finalizing,
                    completed_targets: 2,
                    total_targets: 2,
                },
                cx,
            );
        });
    });
    view.read_with(cx, |view, _| {
        let task = view.tasks.active().expect("cleanup task");
        assert!(task.is_cancelling());
        assert!(matches!(
            task.stage(),
            TaskStage::Cleanup {
                progress: CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    ..
                },
                ..
            }
        ));
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.strip_visible());
        assert!(view.tasks.active().is_some());
        assert!(view.modal.is_none());
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-strip").is_some());
        assert!(window.try_find("task-dock").is_none());
    });
}

#[gpui_kit::test]
fn cleanup_cancel_request_after_backup_published_reports_success(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let task = view.tasks.active().expect("cleanup task");
        assert!(matches!(
            task.stage(),
            TaskStage::Cleanup {
                progress: CleanupProgress {
                    phase: CleanupPhase::CheckingOccupancy,
                    total_targets: 2,
                    ..
                },
                mode: CleanupMode::Backup,
            }
        ));
        assert!(!task.is_cancelling());
    });
    cx.update(|window, cx| {
        window.click("cleanup-progress-cancel", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().expect("cleanup task").is_cancelling());
    });

    // The backup was already published when the cancel request arrived, so the
    // completed outcome must be reported as success rather than rolled back.
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup success outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Leftovers cleaned");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
    });
}

#[gpui_kit::test]
fn cancelled_cleanup_reports_rollback_and_keeps_review_reachable(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_outcome(Ok(CleanupOutcome::Cancelled(CleanupCancellation {
        phase: CleanupPhase::Capturing,
        completed_targets: 1,
        total_targets: 2,
        rolled_back: true,
        mode: CleanupMode::Backup,
    })));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cleanup cancellation outcome");
        assert_eq!(outcome.title, "Cleanup cancelled");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
        let review = view.detached_review.as_ref().expect("detached review");
        match &review.cleanup {
            CleanupState::Cancelled(cancellation) => {
                assert_eq!(cancellation.phase, CleanupPhase::Capturing);
                assert_eq!(cancellation.completed_targets, 1);
                assert_eq!(cancellation.total_targets, 2);
                assert!(cancellation.rolled_back);
            }
            _ => panic!("expected cleanup cancellation state"),
        }
        assert_eq!(review.view.read(cx).session().summary().selected_count, 2);
    });
    cx.update(|window, cx| {
        assert!(window.try_find("task-outcome-review").is_some());
        window.click("task-outcome-review", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::Leftovers {
                cleanup: CleanupState::Cancelled(_),
                ..
            })
        ));
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-cleanup-cancelled").is_some());
        assert!(window.try_find("notice-view-backups").is_none());
    });
    let calls = actions.calls();
    assert_eq!(
        calls.iter().filter(|call| call.as_str() == "clean").count(),
        1
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.as_str() == "list_backups")
            .count(),
        1,
        "cancelled cleanup must not refresh the backup list again"
    );
}

#[gpui_kit::test]
fn cancelled_cleanup_with_incomplete_rollback_warns_about_staging(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_clean_outcome(Ok(CleanupOutcome::Cancelled(CleanupCancellation {
        phase: CleanupPhase::Capturing,
        completed_targets: 2,
        total_targets: 3,
        rolled_back: false,
        mode: CleanupMode::Backup,
    })));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        let outcome = view.tasks.outcome().expect("cleanup cancellation outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert!(outcome.body.contains("staging"), "{}", outcome.body);
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ReviewLeftovers));
        let review = view.detached_review.as_ref().expect("detached review");
        assert!(matches!(
            review.cleanup,
            CleanupState::Cancelled(CleanupCancellation {
                rolled_back: false,
                ..
            })
        ));
    });
    cx.update(|window, cx| {
        window.click("task-outcome-review", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-cleanup-cancelled").is_some());
    });
}

#[gpui_kit::test]
fn uninstall_still_scans_when_baseline_capture_is_unavailable(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_baseline_available(false);
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);

    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
    });
    let calls = actions.calls();
    assert!(calls.contains(&"baseline:contoso".to_string()));
    assert!(calls.contains(&"scan:contoso:standalone".to_string()));
}

#[gpui_kit::test]
fn uninstall_task_dock_tracks_stage_and_process_id(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    let start = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let start = view.tasks.start(
                "Uninstalling Contoso Editor…".to_string(),
                TaskStage::Uninstall {
                    stage: UninstallProgress::State(unis_core::JobState::Elevating),
                    pid: None,
                },
            );
            cx.notify();
            start
        })
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_some());
        assert!(window.try_find("uninstall-progress").is_some());
        assert!(window.try_find("uninstall-progress-stage").is_some());
        assert!(window.try_find("uninstall-progress-pid").is_none());
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_uninstall_progress(
                start.id,
                UninstallProgress::ProcessStarted { pid: 4242 },
                cx,
            );
        });
    });
    view.read_with(cx, |view, _| {
        let task = view.tasks.active().expect("uninstall task");
        assert_eq!(
            task.stage(),
            &TaskStage::Uninstall {
                stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                pid: Some(4242),
            }
        );
    });
    cx.update(|window, cx| {
        window.click("task-details-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("uninstall-progress-pid").is_some());
    });
}

fn assert_dialog_keeps_title_bar_clear(
    window: &mut gpui_kit::Window,
    label: &str,
    footer_height: Pixels,
) {
    let title_bar = window.find("title-bar").bounds();
    let backdrop = window.find("modal-backdrop").bounds();
    let card = window.find("modal-card").bounds();
    let title_bottom = title_bar.origin.y + title_bar.size.height;
    let backdrop_bottom = px(560.) - footer_height;
    assert!(
        title_bar.size.height > px(0.),
        "title bar is not laid out at {label}"
    );
    assert!(
        backdrop.origin.y + px(0.5) >= title_bottom,
        "modal backdrop covers the title bar at {label}: backdrop {backdrop:?}, title bar {title_bar:?}"
    );
    assert!(
        backdrop.origin.x <= px(0.5) && backdrop.origin.x + backdrop.size.width >= px(899.5),
        "modal backdrop must span the window width below the title bar at {label}"
    );
    assert!(
        backdrop.origin.y + backdrop.size.height >= backdrop_bottom - px(0.5)
            && backdrop.origin.y + backdrop.size.height <= backdrop_bottom + px(0.5),
        "modal backdrop must stop at the workspace footer at {label}: {backdrop:?}, footer {footer_height:?}"
    );
    assert!(
        card.origin.y + px(0.5) >= title_bottom,
        "modal card overlaps the title bar at {label}"
    );
    assert!(
        card.origin.x >= px(0.)
            && card.origin.x + card.size.width <= px(900.5)
            && card.origin.y + card.size.height <= px(560.5),
        "modal card overflows the window at {label}"
    );
    for id in ["language-toggle", "theme-toggle"] {
        assert_eq!(
            window.find(id).disabled(),
            Some(true),
            "{id} must stay disabled while a dialog is open at {label}"
        );
    }
}

#[gpui_kit::test]
fn dialogs_keep_the_title_bar_available_for_dragging(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_dialog_keeps_title_bar_clear(window, "uninstall confirmation at 100%", px(0.));
    });
    cx.update(|window, cx| {
        window.click("uninstall-cancel", cx);
        view.update(cx, |view, cx| {
            view.tasks.start(
                "Uninstalling Contoso Editor…".to_string(),
                TaskStage::Uninstall {
                    stage: UninstallProgress::State(unis_core::JobState::Elevating),
                    pid: None,
                },
            );
            cx.notify();
        });
        window.render_frame(cx);
        window.click("open-backups", cx);
        window.render_frame(cx);
    });
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert_dialog_keeps_title_bar_clear(
                window,
                &format!("backups above a running task at {scale}x"),
                metrics::TASK_DOCK_HEIGHT,
            );
        });
    }
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Backups { .. })));
        assert!(view.tasks.active().is_some());
    });
}

#[gpui_kit::test]
fn cancelled_uninstall_shows_result_without_scanning(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_execute_result(Ok(uninstall_result(ExitOutcome::UserCancelled, Some(1602))));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("uninstall outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, "Uninstall cancelled");
        assert!(outcome.body.contains("Contoso Editor"), "{}", outcome.body);
    });
    assert!(!actions.calls().iter().any(|call| call.starts_with("scan:")));
}

#[gpui_kit::test]
fn uninstall_wait_cancel_reaches_the_task_strip_without_losing_the_task(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    let start = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let start = view.tasks.start(
                "Uninstalling Contoso Editor…".to_string(),
                TaskStage::Uninstall {
                    stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                    pid: Some(4242),
                },
            );
            cx.notify();
            start
        })
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("uninstall-progress-cancel").is_some());
        window.click("uninstall-progress-cancel", cx);
        window.render_frame(cx);
    });
    assert!(start.cancel.load(Ordering::SeqCst));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let task = view.tasks.active().expect("uninstall task");
        assert!(task.is_cancelling());
        assert_eq!(task.cancel_effect(), CancelEffect::UninstallWait);
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.strip_visible());
        assert!(view.tasks.active().is_some());
        assert_eq!(
            view.tasks.active().map(|task| task.stage()),
            Some(&TaskStage::Uninstall {
                stage: UninstallProgress::State(unis_core::JobState::WaitingExit),
                pid: Some(4242),
            })
        );
    });
    cx.update(|window, cx| {
        window.click("task-strip-view", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert_eq!(
            window.find("uninstall-progress-cancel").label(),
            Some("Cancelling…")
        );
        assert_eq!(
            window.find("uninstall-progress-cancel").disabled(),
            Some(true)
        );
    });
}

#[gpui_kit::test]
fn stopped_waiting_uninstall_shows_result_without_scanning(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let mut result = uninstall_result(ExitOutcome::WaitCancelled, None);
    result.process_left_running = true;
    actions.set_execute_result(Ok(result));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, _| {
        let outcome = view.tasks.outcome().expect("stopped waiting outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(outcome.title, "Stopped waiting for uninstall");
        assert!(
            outcome.body.contains("may still be running"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("did not force-terminate it"),
            "{}",
            outcome.body
        );
    });
    assert!(!actions.calls().iter().any(|call| call.starts_with("scan:")));
}

#[gpui_kit::test]
fn reboot_required_uninstall_keeps_reboot_banner_in_leftovers(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_execute_result(Ok(uninstall_result(
        ExitOutcome::SuccessRebootRequired,
        Some(3010),
    )));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::Leftovers {
            reboot_required, ..
        }) => assert!(*reboot_required),
        _ => panic!("expected leftovers preview"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-reboot-warning").is_some());
    });
}

#[gpui_kit::test]
fn uninstall_and_cleanup_dialogs_fit_at_supported_scales(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("modal-card").bounds();
            let confirm = window.find("uninstall-confirm").bounds();
            assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
            assert!(
                card.origin.x + card.size.width <= px(901.),
                "modal overflows horizontally at {scale}"
            );
            assert!(
                card.origin.y + card.size.height <= px(561.),
                "modal overflows vertically at {scale}"
            );
            assert!(confirm.size.width > px(0.), "confirm visible at {scale}");
            assert!(confirm.origin.x + confirm.size.width <= px(901.));
            assert!(confirm.origin.y + confirm.size.height <= px(561.));
        });
    }
    cx.update(|window, cx| {
        window.click("uninstall-cancel", cx);
        window.render_frame(cx);
    });
    begin_uninstall(cx);
    run_uninstall(cx);
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let preview = window.find("leftover-preview").bounds();
            let clean = window.find("clean-leftovers").bounds();
            assert!(preview.size.width > px(200.), "preview width at {scale}");
            assert!(preview.size.height > px(100.), "preview height at {scale}");
            assert!(clean.size.width > px(0.), "clean visible at {scale}");
            assert!(clean.origin.x + clean.size.width <= px(901.));
            assert!(clean.origin.y + clean.size.height <= px(561.));
        });
    }
    open_cleanup_confirm(cx);
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let confirm = window.find("leftover-cleanup-confirm").bounds();
            assert!(confirm.size.width > px(0.), "cleanup confirm at {scale}");
            assert!(confirm.origin.x + confirm.size.width <= px(901.));
            assert!(confirm.origin.y + confirm.size.height <= px(561.));
        });
    }
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
        window.render_frame(cx);
    });
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let cancel = window.find("cleanup-progress-cancel").bounds();
            assert!(cancel.size.width > px(0.), "cleanup cancel at {scale}");
            assert!(cancel.origin.x + cancel.size.width <= px(901.));
            assert!(cancel.origin.y + cancel.size.height <= px(561.));
        });
    }
    cx.run_until_parked();
}

#[gpui_kit::test]
fn cleanup_scan_card_fits_at_supported_scales(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
    });
    settle_cleanup_motion(cx);
    cx.update(|window, _| {
        assert!(window.try_find("cleanup-exact-toggle").is_some());
        assert!(window.try_find("scan-target-input").is_none());
    });
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("cleanup-scan-card").bounds();
            let global = window.find("scan-global").bounds();
            let toggle = window.find("cleanup-exact-toggle").bounds();
            assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
            assert!(
                card.origin.x + card.size.width <= px(901.),
                "cleanup scan card overflows horizontally at {scale}"
            );
            assert!(global.size.width > px(0.), "global scan visible at {scale}");
            assert!(global.origin.x + global.size.width <= px(901.));
            assert!(
                toggle.size.width > px(0.),
                "exact toggle visible at {scale}"
            );
            assert!(toggle.origin.x + toggle.size.width <= px(901.));
            if window.try_find("scan-target-input").is_none() {
                window.click("cleanup-exact-toggle", cx);
                window.render_frame(cx);
            }
            let input = window.find("scan-target-input").bounds();
            let start = window.find("cleanup-scan-exact").bounds();
            assert!(input.size.width > px(0.), "scan input visible at {scale}");
            assert!(start.size.width > px(0.), "scan button visible at {scale}");
            assert!(start.origin.x + start.size.width <= px(901.));
        });
    }
    let report = fake_broken_ref_report();
    let skipped_rows = report.skipped_offline_or_removable.len();
    view.update(cx, |view, cx| {
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.cleanup_broken_skipped_row_sizes = capture_row_sizes(skipped_rows, 96.);
        view.broken_ref_selection.clear();
        view.broken_ref_selection
            .insert("shell:contoso".to_string());
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.rebuild_broken_ref_list();
        view.sweep_report_options = Some((false, true));
        cx.notify();
    });
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("cleanup-broken-card").bounds();
            assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
            assert!(
                card.origin.x + card.size.width <= px(901.),
                "broken-reference card overflows horizontally at {scale}"
            );
            for id in [
                "cleanup-scan-broken",
                "cleanup-broken-toolbar",
                "cleanup-broken-cleanup-selected",
                "cleanup-broken-result",
            ] {
                let bounds = window.find(id).bounds();
                assert!(bounds.size.width > px(0.), "{id} visible at {scale}");
                assert!(
                    bounds.origin.x >= px(0.) && bounds.origin.x + bounds.size.width <= px(901.),
                    "{id} overflows horizontally at {scale}"
                );
            }
        });
    }
    view.update(cx, |view, cx| {
        let advisories = fake_runtime_advisories();
        view.cleanup_section = crate::cleanup_page::CleanupSection::Runtimes;
        view.cleanup_motion = None;
        view.runtime_advisories = Some(std::rc::Rc::new(advisories));
        view.rebuild_runtime_list();
        cx.notify();
    });
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("cleanup-runtimes-card").bounds();
            assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
            assert!(
                card.origin.x + card.size.width <= px(901.),
                "shared-runtime card overflows horizontally at {scale}"
            );
            for id in [
                "cleanup-scan-runtimes",
                "cleanup-runtimes-result",
                "cleanup-runtime-item-0",
            ] {
                let bounds = window.find(id).bounds();
                assert!(bounds.size.width > px(0.), "{id} visible at {scale}");
                assert!(
                    bounds.origin.x >= px(0.) && bounds.origin.x + bounds.size.width <= px(901.),
                    "{id} overflows horizontally at {scale}"
                );
            }
        });
    }
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn global_leftover_preview_scrolls_with_long_results(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let report = LeftoverReport {
        app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
        app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
        items: (0..30)
            .map(|index| ClassifiedLeftover {
                candidate: LeftoverCandidate {
                    target: LeftoverTarget::FileSystem(PathBuf::from(format!(
                        r"C:\Program Files\OldApp{index}"
                    ))),
                    source: LeftoverSource::InstallLocation,
                    ownership: OwnershipEvidence::NameMatch,
                    path_facts: Some(PathFacts::default()),
                },
                classification: LeftoverClass::NeedsReview,
                reason: LeftoverReason::NameMatchRequiresReview,
                observed_size_bytes: Some(1024),
            })
            .collect(),
        diff: None,
    };
    actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&view, cx);
    let (initial_range, total_rows) = view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.read(cx);
        (
            preview.visible_row_range(),
            preview.session().preview().items.len() + 2,
        )
    });
    assert!(
        !initial_range.is_empty() && initial_range.end - initial_range.start < 32,
        "only the visible rows are built for a long review: {initial_range:?}"
    );
    cx.update(|window, cx| {
        let container = window.find("cleanup-leftover-result").bounds();
        let preview = window.find("leftover-preview").bounds();
        let row0 = window.find("leftover-row-0").bounds();
        let page = window.find("cleanup-page").bounds();
        assert!(
            container.size.height > px(140.),
            "the result list should use the available cleanup workspace: {container:?}"
        );
        assert!(
            container.origin.y >= page.origin.y
                && container.origin.y + container.size.height
                    <= page.origin.y + page.size.height + px(1.),
            "the result list stays inside the cleanup page: {container:?} vs {page:?}"
        );
        assert!(
            preview.origin.y >= container.origin.y
                && preview.origin.y + preview.size.height
                    <= container.origin.y + container.size.height + px(1.),
            "the preview stays inside the cleanup container: {preview:?} vs {container:?}"
        );
        assert!(row0.size.height > px(0.), "first result row is rendered");
        window.scroll(
            "leftover-preview-list-frame",
            ScrollDelta::Pixels(point(px(0.), px(-800.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    let (scrolled_range, first_visible) = view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.read(cx);
        assert!(
            preview.scroll_top() > px(0.),
            "the virtual list scrolls through long results"
        );
        (
            preview.visible_row_range(),
            preview.first_visible_item().expect("visible item"),
        )
    });
    assert!(
        scrolled_range.start > initial_range.start,
        "scrolling advances the rendered window: {initial_range:?} -> {scrolled_range:?}"
    );
    assert!(first_visible > 0);
    assert!(scrolled_range.end < total_rows);
    cx.update(|window, _| {
        assert!(window.try_find("leftover-row-0").is_none());
        assert!(
            window
                .try_find(format!("leftover-row-{first_visible}"))
                .is_some(),
            "the rows scrolled into view are rendered"
        );
    });
    view.read_with(cx, |view, _| {
        assert!(view.cleanup_leftover_review.is_some());
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn backups_modal_lists_and_restores_with_conflict_confirmation(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let manifest = cleanup_manifest();
    actions.set_restore_plan_result(Ok(RestorePlan {
        manifest: manifest.clone(),
        items: vec![RestorePlanItem {
            target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso")),
            exists: true,
        }],
    }));
    actions.set_restore_result(Ok(RestoreReport {
        backup_id: manifest.id.clone(),
        restored_count: 1,
        overwritten_count: 1,
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.backups.items.as_ref().map(Vec::len), Some(2));
    });
    cx.update(|window, cx| {
        window.click("open-backups", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Backups { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("backup-row-0").is_some());
        assert!(window.try_find("backup-restore-0").is_some());
        assert!(window.try_find("backup-delete-0").is_some());
        assert!(window.try_find("backup-restore-1").is_some());
    });

    cx.update(|window, cx| {
        window.click("backup-restore-0", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::RestoreConfirm {
            plan, overwrite, ..
        }) => {
            assert!(!overwrite);
            assert_eq!(plan.conflict_count(), 1);
        }
        _ => panic!("expected restore confirmation"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("restore-conflict-warning").is_some());
    });
    cx.update(|window, cx| {
        window.click("restore-confirm", cx);
    });
    cx.run_until_parked();
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call.starts_with("restore:"))
    );

    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("restore-overwrite", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::RestoreConfirm { overwrite, .. }) => assert!(*overwrite),
        _ => panic!("expected restore confirmation"),
    });
    cx.update(|window, cx| {
        window.click("restore-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("restore outcome on TaskBoard");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Restore complete");
        assert!(
            outcome.body.contains("Overwritten: 1"),
            "body: {}",
            outcome.body
        );
    });
    assert!(
        actions
            .calls()
            .contains(&"prepare_restore:1700000000-contoso".to_string())
    );
    assert!(
        actions
            .calls()
            .contains(&"restore:1700000000-contoso:true".to_string())
    );
}

#[gpui_kit::test]
fn backups_without_conflicts_restore_directly(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("open-backups", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("backup-restore-0", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("restore-conflict-warning").is_none());
        assert!(window.try_find("restore-overwrite").is_none());
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::RestoreConfirm { overwrite, .. }) => assert!(!overwrite),
        _ => panic!("expected restore confirmation"),
    });
    cx.update(|window, cx| {
        window.click("restore-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("restore outcome on TaskBoard");
        assert_eq!(outcome.tone, NoticeTone::Success);
    });
    assert!(
        actions
            .calls()
            .contains(&"restore:1700000000-contoso:false".to_string())
    );
}

#[gpui_kit::test]
fn deleting_backup_confirms_and_reports_failure(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_delete_result(Err("Contoso backup is locked".to_string()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("open-backups", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("backup-delete-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::DeleteBackupConfirm { .. })
        ));
    });
    cx.update(|window, cx| {
        window.click("delete-backup-back", cx);
        window.render_frame(cx);
        window.click("backup-delete-0", cx);
        window.render_frame(cx);
        window.click("delete-backup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::Backups { error: Some(error) }) => {
            assert!(error.contains("Contoso backup is locked"), "error: {error}");
        }
        _ => panic!("expected backups modal with error"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("backups-error-banner").is_some());
    });
    assert!(
        actions
            .calls()
            .contains(&"delete:1700000000-contoso".to_string())
    );

    actions.set_delete_result(Ok(()));
    cx.update(|window, cx| {
        window.click("backup-delete-1", cx);
        window.render_frame(cx);
        window.click("delete-backup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("delete outcome on TaskBoard");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Backup deleted");
    });
    assert!(
        actions
            .calls()
            .contains(&"delete:1700000100-fabrikam".to_string())
    );
}

fn history_reboot_pending_kind(timestamp: u64) -> HistoryKind {
    let app = app("registry:hkcu:64:Contoso", "Contoso Editor");
    let mut result = uninstall_result(ExitOutcome::SuccessRebootRequired, Some(3010));
    result.app_id = app.id.clone();
    let mut receipt = UninstallReceipt::after_vendor(&app, &result, Some(&[]), Some(false));
    receipt.verification = UninstallVerification {
        state: RemovalState::RebootPending,
        registration_present: Some(true),
        installation_present: Some(true),
    };
    let _ = timestamp;
    HistoryKind::Uninstall {
        app_id: app.id.clone(),
        app_name: app.name.clone(),
        receipt: Some(receipt),
        error: None,
        rechecked_at: None,
    }
}

fn history_backend_with_entries(entries: Vec<(u64, HistoryKind)>) -> Arc<MemoryHistoryBackend> {
    let mut history = OperationHistory::default();
    for (timestamp, kind) in entries.into_iter().rev() {
        history.push(timestamp, kind);
    }
    Arc::new(MemoryHistoryBackend::new(HistoryRefresh {
        history,
        utc_offset_seconds: 8 * 3_600,
        rechecked: 0,
    }))
}

#[gpui_kit::test]
fn history_page_lists_outcomes_and_marks_restorable_cleanups(cx: &mut TestAppContext) {
    let backend = history_backend_with_entries(vec![
        (1_700_000_100, history_reboot_pending_kind(1_700_000_100)),
        (
            1_700_000_200,
            HistoryKind::Cleanup {
                app_name: Some("Contoso Editor".to_string()),
                backup_id: Some("1700000000-contoso".to_string()),
                quarantined_targets: 2,
                permanently_deleted_targets: 0,
                skipped_targets: 1,
                cancelled: false,
                rolled_back: false,
            },
        ),
        (
            1_700_000_300,
            HistoryKind::Uninstall {
                app_id: "contoso".to_string(),
                app_name: "Contoso Editor".to_string(),
                receipt: None,
                error: Some("access denied".to_string()),
                rechecked_at: None,
            },
        ),
    ]);
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_history(
        cx,
        FakeSource::ok(fixture_apps()),
        actions,
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("ctrl-5");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::History);
        assert!(view.history.loaded);
        assert_eq!(view.history.history.entries.len(), 3);
    });
    cx.update(|window, _| {
        assert!(window.try_find("history-entry-0").is_some());
        assert!(window.try_find("history-entry-1").is_some());
        assert!(window.try_find("history-entry-2").is_some());
        assert!(window.try_find("history-restore-1").is_some());
        assert!(window.try_find("history-restore-0").is_none());
        assert!(window.try_find("history-restore-2").is_none());
        assert!(window.try_find("history-reboot-hint").is_some());
    });
}

#[gpui_kit::test]
fn history_restore_selection_only_restores_checked_items(cx: &mut TestAppContext) {
    let manifest = cleanup_manifest();
    let first = LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso"));
    let second = LeftoverTarget::FileSystem(PathBuf::from(r"C:\ProgramData\Contoso"));
    let actions = Arc::new(FakeActions::new());
    actions.set_restore_plan_result(Ok(RestorePlan {
        manifest: manifest.clone(),
        items: vec![
            RestorePlanItem {
                target: first.clone(),
                exists: false,
            },
            RestorePlanItem {
                target: second.clone(),
                exists: false,
            },
        ],
    }));
    actions.set_restore_result(Ok(RestoreReport {
        backup_id: manifest.id.clone(),
        restored_count: 2,
        overwritten_count: 0,
    }));
    let backend = history_backend_with_entries(vec![(
        1_700_000_100,
        HistoryKind::Cleanup {
            app_name: Some("Contoso Editor".to_string()),
            backup_id: Some(manifest.id.clone()),
            quarantined_targets: 2,
            permanently_deleted_targets: 0,
            skipped_targets: 0,
            cancelled: false,
            rolled_back: false,
        },
    )]);
    let (view, cx) = open_view_with_history(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("ctrl-5");
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("history-restore-0", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::RestoreConfirm {
                origin: super::RestoreOrigin::History,
                ..
            })
        ));
    });
    cx.update(|window, cx| {
        window.click("restore-item-check-1", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::RestoreConfirm { selected, .. }) => {
            assert_eq!(selected, &vec![true, false]);
        }
        _ => panic!("expected restore confirmation"),
    });
    cx.update(|window, cx| {
        window.click("restore-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let calls = actions.restore_selected_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, manifest.id);
    assert_eq!(calls[0].1, vec![r"C:\Program Files\Contoso".to_string()]);
    assert!(!calls[0].2);
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call.starts_with("restore:")),
        "a partial selection must not restore the whole backup"
    );
    let recorded = backend.recorded();
    assert_eq!(recorded.len(), 1);
    assert!(matches!(
        &recorded[0],
        HistoryKind::Restore {
            restored_targets: 1,
            overwritten_targets: 0,
            selected: true,
            ..
        }
    ));
}

#[gpui_kit::test]
fn history_records_uninstall_and_cleanup_outcomes(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let backend = Arc::new(MemoryHistoryBackend::empty());
    let (view, cx) = open_view_with_history(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    open_cleanup_confirm(cx);
    cx.update(|window, cx| {
        window.click("leftover-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let recorded = backend.recorded();
    assert_eq!(recorded.len(), 2);
    assert!(matches!(&recorded[0], HistoryKind::Uninstall { .. }));
    assert!(matches!(
        &recorded[1],
        HistoryKind::Cleanup {
            quarantined_targets: 1,
            skipped_targets: 0,
            cancelled: false,
            ..
        }
    ));
    view.read_with(cx, |view, _| {
        assert_eq!(view.history.history.entries.len(), 2);
        assert!(view.history.save_error.is_none());
    });
}

#[gpui_kit::test]
fn history_load_error_offers_retry(cx: &mut TestAppContext) {
    let backend = Arc::new(MemoryHistoryBackend::failing_load("disk unreadable"));
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_history(
        cx,
        FakeSource::ok(fixture_apps()),
        actions,
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("ctrl-5");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(!view.history.loaded);
        assert_eq!(view.history.error.as_deref(), Some("disk unreadable"));
    });
    cx.update(|window, _| {
        assert!(window.try_find("history-error").is_some());
        assert!(window.try_find("history-retry").is_some());
    });
}

#[gpui_kit::test]
fn backups_load_error_offers_retry_and_empty_state(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_backups_result(Err("quarantine unreadable".to_string()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("open-backups", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.backups.items.is_none());
        assert_eq!(view.backups.error.as_deref(), Some("quarantine unreadable"));
    });
    cx.update(|window, _| {
        assert!(window.try_find("backups-error").is_some());
        assert!(window.try_find("backups-retry").is_some());
    });

    actions.set_backups_result(Ok(Vec::new()));
    cx.update(|window, cx| {
        window.click("backups-retry", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.backups.items.as_ref().map(Vec::len), Some(0));
        assert!(view.backups.error.is_none());
    });
    cx.update(|window, _| {
        assert!(window.try_find("backups-empty").is_some());
    });
}

#[gpui_kit::test]
fn backups_and_restore_dialogs_fit_at_supported_scales(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::ZhCn);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("open-backups", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("modal-card").bounds();
            let restore = window.find("backup-restore-0").bounds();
            let delete = window.find("backup-delete-0").bounds();
            assert!(card.origin.x >= px(0.) && card.origin.y >= px(0.));
            assert!(card.origin.x + card.size.width <= px(901.));
            assert!(card.origin.y + card.size.height <= px(561.));
            assert!(restore.size.width > px(0.), "restore visible at {scale}");
            assert!(delete.size.width > px(0.), "delete visible at {scale}");
            assert!(restore.origin.x + restore.size.width <= px(901.));
            assert!(delete.origin.x + delete.size.width <= px(901.));
        });
    }
    cx.update(|window, cx| {
        window.click("backup-restore-0", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let confirm = window.find("restore-confirm").bounds();
            let card = window.find("modal-card").bounds();
            assert!(card.origin.x + card.size.width <= px(901.));
            assert!(card.origin.y + card.size.height <= px(561.));
            assert!(confirm.size.width > px(0.), "confirm visible at {scale}");
            assert!(confirm.origin.x + confirm.size.width <= px(901.));
            assert!(confirm.origin.y + confirm.size.height <= px(561.));
        });
    }
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::RestoreConfirm { .. })));
    });
}

#[gpui_kit::test]
fn keyboard_opens_uninstall_with_delete_and_closes_with_escape(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.simulate_keystrokes("delete");
    view.read_with(cx, |view, _| {
        assert!(
            view.modal.is_none(),
            "search focus must not trigger uninstall"
        );
    });
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .table
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
    cx.simulate_keystrokes("delete");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::UninstallConfirm { .. })));
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        let view = view.read(cx);
        assert!(view.modal.is_none());
        assert!(view.search.read(cx).focus_handle(cx).is_focused(window));
    });
}

#[gpui_kit::test]
fn search_shortcut_follows_the_active_page_and_delete_is_list_only(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.render_frame(cx));

    cx.simulate_keystrokes("ctrl-7");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
    });

    cx.simulate_keystrokes("delete");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(
            view.modal.is_none(),
            "delete must not uninstall from a hidden list"
        );
    });

    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let view = view.read(cx);
        assert!(
            view.settings_search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert!(!view.search.read(cx).focus_handle(cx).is_focused(window));
    });

    // Leaving Settings with the filter focused hands focus to the page root so
    // shortcuts keep working on the list page.
    cx.simulate_keystrokes("ctrl-1");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).page_focus.is_focused(window));
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.simulate_keystrokes("ctrl-7");
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| window.render_frame(cx));

    cx.simulate_keystrokes("ctrl-6");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let view = view.read(cx);
        assert!(view.cleanup_exact_scan_open);
        assert!(window.try_find("scan-target-input").is_some());
        assert!(
            view.scan_target_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.simulate_keystrokes("ctrl-5");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::History);
    });
    cx.simulate_keystrokes("delete");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none(), "delete must ignore history rows");
    });

    cx.simulate_keystrokes("ctrl-1");
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("delete");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(super::Modal::UninstallConfirm { .. })
        ));
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        window.render_frame(cx);
        let view = view.read(cx);
        assert!(!view.search.read(cx).focus_handle(cx).is_focused(window));
        assert!(matches!(
            view.modal,
            Some(super::Modal::UninstallConfirm { .. })
        ));
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
}

#[gpui_kit::test]
fn closed_review_stays_available_with_selection_and_scroll(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let report = LeftoverReport {
        app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
        app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
        items: (0..30)
            .map(|index| ClassifiedLeftover {
                candidate: LeftoverCandidate {
                    target: LeftoverTarget::FileSystem(PathBuf::from(format!(
                        r"C:\Program Files\Contoso Archive {index}"
                    ))),
                    source: LeftoverSource::InstallLocation,
                    ownership: OwnershipEvidence::NameMatch,
                    path_facts: Some(PathFacts::default()),
                },
                classification: LeftoverClass::NeedsReview,
                reason: LeftoverReason::NameMatchRequiresReview,
                observed_size_bytes: Some(1024),
            })
            .collect(),
        diff: None,
    };
    actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));

    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        for id in [
            "cleanup-page",
            "cleanup-scan-card",
            "cleanup-leftover-result",
            "leftover-selection-bar",
            "cleanup-leftover-footer",
            "leftover-preview-list-frame",
        ] {
            eprintln!("{id}: {:?}", window.find(id).bounds());
        }
    });
    expand_leftover_apps(&view, cx);
    reveal_leftover_items(cx);
    let first_visible_item = view.read_with(cx, |view, cx| {
        let items = inline_review(view).view.read(cx).visible_items();
        items[items.len() / 2]
    });
    cx.update(|window, cx| {
        window.click(format!("leftover-item-{first_visible_item}"), cx);
        window.render_frame(cx);
        window.scroll(
            "leftover-preview-list-frame",
            ScrollDelta::Pixels(point(px(0.), px(-800.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    let (review_id, saved_scroll, saved_range, saved_first_item) =
        view.read_with(cx, |view, cx| {
            let preview = inline_review(view).view.clone();
            let review_id = preview.entity_id();
            let preview = preview.read(cx);
            assert_eq!(preview.session().summary().selected_count, 1);
            (
                review_id,
                preview.scroll_top(),
                preview.visible_row_range(),
                preview.first_visible_item().expect("visible item"),
            )
        });
    assert!(
        saved_scroll > px(0.),
        "the review should be scrolled before it is hidden"
    );
    assert!(saved_range.start > 0, "the first rows scrolled out of view");
    assert!(saved_first_item > 0);
    cx.update(|window, _| {
        assert!(window.try_find("leftover-row-0").is_none());
        assert!(
            window
                .try_find(format!("leftover-item-{saved_first_item}"))
                .is_some()
        );
    });

    close_leftover_preview(cx);
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        assert!(view.modal.is_none());
        assert!(view.cleanup_leftover_review.is_none());
        assert!(!view.tasks.has_bar());
        let review = view.detached_review.as_ref().expect("detached review");
        assert_eq!(review.view.entity_id(), review_id);
        let preview = review.view.read(cx);
        assert_eq!(preview.session().summary().selected_count, 1);
        assert_eq!(preview.scroll_top(), saved_scroll);
    });
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_some());
        assert!(window.try_find("task-strip").is_none());
    });

    cx.update(|window, cx| {
        window.click("review-resume", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.clone();
        assert_eq!(preview.entity_id(), review_id);
        let preview = preview.read(cx);
        assert_eq!(preview.session().summary().selected_count, 1);
        assert_eq!(preview.scroll_top(), saved_scroll);
        assert_eq!(preview.visible_row_range(), saved_range);
        assert_eq!(preview.first_visible_item(), Some(saved_first_item));
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-row-0").is_none());
        assert!(
            window
                .try_find(format!("leftover-item-{saved_first_item}"))
                .is_some(),
            "resuming a review keeps its scroll position"
        );
    });

    close_leftover_preview(cx);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(view.cleanup_leftover_review.is_none());
        assert!(view.detached_review.is_some());
    });
    cx.update(|window, cx| {
        assert!(window.try_find("review-strip").is_some());
        window.click("review-discard", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.detached_review.is_none()));
    cx.update(|window, _| assert!(window.try_find("review-strip").is_none()));
}

#[gpui_kit::test]
fn large_global_review_stays_virtualized_and_reopens_from_view_last_results(
    cx: &mut TestAppContext,
) {
    const ITEM_COUNT: usize = 7_700;
    let actions = Arc::new(FakeActions::new());
    let report = LeftoverReport {
        app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
        app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
        items: (0..ITEM_COUNT)
            .map(|index| ClassifiedLeftover {
                candidate: LeftoverCandidate {
                    target: LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        format!(r"Software\Contoso\Leftovers\Item{index:05}"),
                    )),
                    source: LeftoverSource::SoftwareRegistryKey,
                    ownership: OwnershipEvidence::NameMatch,
                    path_facts: Some(PathFacts::default()),
                },
                classification: LeftoverClass::NeedsReview,
                reason: LeftoverReason::NameMatchRequiresReview,
                observed_size_bytes: None,
            })
            .collect(),
        diff: None,
    };
    actions.set_scan_result(Ok(LeftoverPreviewSession::from_report(&report)));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));

    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.read(cx);
        assert_eq!(preview.visible_row_range(), 0..1);
        assert!(preview.visible_items().is_empty());
    });
    cx.update(|window, _| {
        assert!(
            window.try_find("leftover-item-0").is_none(),
            "large results start collapsed by app"
        );
    });
    expand_leftover_apps(&view, cx);

    let (review_id, first_range) = view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.clone();
        let review_id = preview.entity_id();
        let preview = preview.read(cx);
        assert_eq!(preview.counts().needs_review, ITEM_COUNT);
        assert_eq!(preview.summary().selected_count, 0);
        (review_id, preview.visible_row_range())
    });
    assert_eq!(first_range.start, 0);
    assert!(
        first_range.end - first_range.start < 32,
        "a large review builds only a bounded window of rows: {first_range:?}"
    );
    cx.update(|window, _| {
        assert!(window.try_find("leftover-row-0").is_some());
        assert!(window.try_find("leftover-row-5000").is_none());
    });

    reveal_leftover_items(cx);
    let first_visible_item = view.read_with(cx, |view, cx| {
        let items = inline_review(view).view.read(cx).visible_items();
        items[items.len() / 2]
    });
    cx.update(|window, cx| {
        window.click(format!("leftover-item-{first_visible_item}"), cx);
        window.render_frame(cx);
        window.scroll(
            "leftover-preview-list-frame",
            ScrollDelta::Pixels(point(px(0.), px(-5_000.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    let (scrolled_range, visible_item) = view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.read(cx);
        assert!(preview.scroll_top() > px(4_500.));
        assert_eq!(preview.summary().selected_count, 1);
        let items = preview.visible_items();
        assert!(items.len() >= 2, "several rows fit in the viewport");
        (preview.visible_row_range(), items[items.len() / 2])
    });
    assert!(visible_item > 0);
    assert!(scrolled_range.start > first_range.start);
    cx.update(|window, cx| {
        assert!(window.try_find("leftover-row-0").is_none());
        window.click(format!("leftover-item-{visible_item}"), cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(
            inline_review(view).view.read(cx).summary().selected_count,
            2
        );
    });

    cx.update(|window, cx| {
        window.scroll(
            "leftover-preview-list-frame",
            ScrollDelta::Pixels(point(px(0.), px(-1_000_000.))),
            cx,
        );
        window.render_frame(cx);
    });
    settle_scroll(cx);
    let (last_range, last_scroll) = view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.read(cx);
        (preview.visible_row_range(), preview.scroll_top())
    });
    assert_eq!(
        last_range.end,
        ITEM_COUNT + 2,
        "the inferred-app and files headers precede every item"
    );
    assert!(last_range.end - last_range.start < 32);
    cx.update(|window, _| {
        assert!(
            window
                .try_find(format!("leftover-item-{}", ITEM_COUNT - 1))
                .is_some()
        );
    });

    close_leftover_preview(cx);
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_some());
    });

    open_scan_from_cleanup_page(cx);
    cx.update(|window, _| {
        assert_eq!(
            window.find("scan-global").label(),
            Some("View last results")
        );
    });
    cx.update(|window, cx| {
        window.click("scan-global", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(
        scan_global_calls(&actions),
        1,
        "reopening the cached global result must not scan again"
    );

    view.read_with(cx, |view, cx| {
        let preview = inline_review(view).view.clone();
        assert_eq!(preview.entity_id(), review_id);
        let preview = preview.read(cx);
        assert_eq!(preview.summary().selected_count, 2);
        assert_eq!(preview.scroll_top(), last_scroll);
        assert_eq!(preview.visible_row_range(), last_range);
    });
    cx.update(|window, _| {
        assert!(window.try_find("leftover-row-0").is_none());
        assert!(
            window
                .try_find(format!("leftover-item-{}", ITEM_COUNT - 1))
                .is_some()
        );
    });
}

#[gpui_kit::test]
fn hiding_and_restoring_a_task_preserves_focus_and_disclosure(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let start = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let start = view.tasks.start(
                "Scanning this PC for leftovers…".to_string(),
                TaskStage::Scan(LeftoverScanProgress::default()),
            );
            view.tasks.toggle_details();
            cx.notify();
            start
        })
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.task_focus.focus(window, cx));
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.details_open());
        assert!(view.tasks.dock_visible());
    });

    cx.update(|window, cx| {
        window.click("task-hide", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.strip_visible());
        assert!(view.tasks.details_open());
    });
    cx.update(|window, cx| {
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        assert!(window.try_find("task-strip").is_some());
    });

    cx.update(|window, cx| {
        window.click("task-strip-view", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.tasks.dock_visible());
        assert!(view.tasks.details_open());
    });
    cx.update(|window, cx| {
        assert!(view.read(cx).task_focus.is_focused(window));
        assert!(window.try_find("task-details").is_some());
    });

    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| assert!(view.tasks.strip_visible()));
    cx.update(|window, cx| {
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });

    cx.update(|window, cx| {
        window.click("task-strip-view", cx);
        window.render_frame(cx);
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(
                view.tasks.finish_with_outcome(
                    start.id,
                    TaskOutcome::new(
                        NoticeTone::Info,
                        "Scan complete",
                        "Contoso results are ready"
                    )
                    .with_backups(),
                )
            );
            cx.notify();
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.outcome().is_none());
        assert!(!view.tasks.has_bar());
    });
    cx.update(|window, cx| {
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
    });
}

#[gpui_kit::test]
fn task_bar_reflows_between_dock_and_strip_with_full_motion(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let appearance = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        appearance,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tasks.start(
                "Scanning this PC for leftovers…".to_string(),
                TaskStage::Scan(LeftoverScanProgress::default()),
            );
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_DOCK_HEIGHT
        );
        window.click("task-hide", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_DOCK_HEIGHT
        );
    });
    cx.executor().advance_clock(Duration::from_millis(90));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let height = window.find("task-bar").bounds().size.height;
        assert!(height < metrics::TASK_DOCK_HEIGHT);
        assert!(height > metrics::TASK_STRIP_HEIGHT);
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_STRIP_HEIGHT
        );
        window.click("task-strip-view", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_STRIP_HEIGHT
        );
    });
    cx.executor().advance_clock(Duration::from_millis(90));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let height = window.find("task-bar").bounds().size.height;
        assert!(height > metrics::TASK_STRIP_HEIGHT);
        assert!(height < metrics::TASK_DOCK_HEIGHT);
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_DOCK_HEIGHT
        );
        assert!(view.read(cx).task_focus.is_focused(window));
    });
}

#[gpui_kit::test]
fn reduced_motion_switches_task_bar_geometry_immediately(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Reduced,
        ..UiSettings::default()
    }));
    let appearance = SharedAppearanceSource::new(supported_mica_system());
    let (view, cx) = open_view_with_appearance(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
        appearance,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tasks.start(
                "Scanning this PC for leftovers…".to_string(),
                TaskStage::Scan(LeftoverScanProgress::default()),
            );
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("task-hide", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("task-bar").bounds().size.height,
            metrics::TASK_STRIP_HEIGHT
        );
    });
}

#[gpui_kit::test]
fn hidden_cleanup_rescan_returns_a_continue_decision_without_reopening_a_modal(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
    });

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let Some(Modal::Leftovers {
                view: review,
                app_name,
                reboot_required,
                rescan,
                ..
            }) = view.modal.take()
            else {
                panic!("expected the leftover review");
            };
            view.detach_review(
                review.clone(),
                app_name.clone(),
                reboot_required,
                rescan.clone(),
                ReviewFreshness::CachedOrStale,
                CleanupState::Idle,
                cx,
            );
            let start = view.tasks.start(
                "Refreshing leftovers…".to_string(),
                TaskStage::Scan(LeftoverScanProgress::default()),
            );
            assert!(view.tasks.hide(), "the user left the task view");
            assert!(view.tasks.finish(start.id));
            view.finish_cleanup_rescan(
                Ok(leftover_session()),
                review,
                app_name,
                reboot_required,
                rescan,
                cx,
            );
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(
            view.modal.is_none(),
            "a hidden task must not reopen a modal"
        );
        let outcome = view.tasks.outcome().expect("cleanup decision outcome");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ContinueCleanup));
        assert!(view.detached_review.is_some());
    });
    cx.update(|window, cx| {
        assert!(window.try_find("task-outcome-continue").is_some());
        window.click("task-outcome-continue", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call == "clean" || call == "clean_permanent")
    );
}

#[gpui_kit::test]
fn task_outcome_fits_long_copy_at_supported_scales_themes_and_languages(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    let mut current_locale = Locale::En;

    for dark in [false, true] {
        if dark {
            cx.update(|window, cx| {
                window.click("theme-toggle", cx);
                window.render_frame(cx);
            });
            cx.update(|_, cx| assert!(cx.theme().is_dark()));
        }
        for locale in [Locale::En, Locale::ZhCn] {
            if current_locale != locale {
                cx.update(|window, cx| {
                    window.click("language-toggle", cx);
                    window.render_frame(cx);
                });
                current_locale = locale;
            }
            let strings = locale.strings();
            let body = match locale {
                Locale::En => {
                    "unis checked Contoso Archive, Fabrikam Viewer, Northwind Notes, \
                     Tailspin Tools, and Woodgrove Photos. "
                        .repeat(8)
                }
                Locale::ZhCn | Locale::ZhTw => {
                    "unis 检查了 Contoso 归档、Fabrikam 阅读器、Northwind 笔记和 Tailspin 工具中的待确认项目。"
                        .repeat(8)
                }
            };
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.tasks.show_outcome(
                        TaskOutcome::new(
                            NoticeTone::Warning,
                            format!(
                                "{} · Contoso Archive",
                                strings.leftover_cleanup_confirm_title
                            ),
                            body.clone(),
                        )
                        .with_backups(),
                    );
                    view.task_focus.focus(window, cx);
                    cx.notify();
                });
                window.render_frame(cx);
            });
            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                cx.simulate_window_scale_factor_change(handle, scale);
                cx.simulate_window_resize(handle, size(px(900.), px(560.)));
                cx.update(|window, cx| {
                    window.render_frame(cx);
                    window.scroll(
                        "task-outcome",
                        ScrollDelta::Pixels(point(px(0.), px(-2_000.))),
                        cx,
                    );
                    window.render_frame(cx);
                    let outcome = window.find("task-outcome").bounds();
                    let action = window.find("task-outcome-backups").bounds();
                    let dismiss = window.find("task-outcome-dismiss").bounds();
                    assert!(outcome.origin.x >= px(0.) && outcome.origin.y >= px(0.));
                    assert!(outcome.origin.x + outcome.size.width <= px(901.));
                    assert!(outcome.origin.y + outcome.size.height <= px(561.));
                    assert!(
                        action.size.width > px(0.),
                        "primary action visible at {scale}% in {locale:?}, dark={dark}"
                    );
                    assert!(action.origin.y >= outcome.origin.y - px(1.));
                    assert!(
                        action.origin.y + action.size.height
                            <= outcome.origin.y + outcome.size.height + px(1.),
                        "the outcome scroll reaches its primary action"
                    );
                    assert!(dismiss.size.width > px(0.));
                    assert_eq!(
                        window.find("task-outcome-backups").label(),
                        Some(strings.view_backups.as_str())
                    );
                });
            }
        }
    }
}

#[gpui_kit::test]
fn review_strip_fits_long_names_at_supported_scales_themes_and_languages(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    open_scan_from_cleanup_page(cx);
    submit_manual_scan(
        cx,
        "Contoso Workspace Companion for Enterprise Teams and Shared Projects",
    );
    view.read_with(cx, |view, _| {
        assert!(view.cleanup_leftover_review.is_some());
        assert!(view.modal.is_none());
    });
    close_leftover_preview(cx);
    cx.update(|window, cx| window.render_frame(cx));

    for (index, locale) in [Locale::En, Locale::ZhCn].into_iter().enumerate() {
        if index > 0 {
            cx.update(|window, cx| {
                window.click("language-toggle", cx);
                window.render_frame(cx);
            });
        }
        let strings = locale.strings();
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                let strip = window.find("review-strip").bounds();
                let resume = window.find("review-resume").bounds();
                let discard = window.find("review-discard").bounds();
                assert!(strip.origin.x >= px(0.) && strip.origin.y >= px(0.));
                assert!(strip.origin.x + strip.size.width <= px(901.));
                assert!(strip.origin.y + strip.size.height <= px(561.));
                assert!(resume.size.width > px(0.));
                assert!(discard.size.width > px(0.));
                assert!(resume.origin.x + resume.size.width <= px(901.));
                assert!(discard.origin.x + discard.size.width <= px(901.));
                assert_eq!(
                    window.find("review-resume").label(),
                    Some(strings.review_resume_action.as_str())
                );
            });
        }
    }
    cx.update(|window, cx| {
        window.click("theme-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|_, cx| assert!(cx.theme().is_dark()));
    view.read_with(cx, |view, _| {
        assert!(view.detached_review.is_some());
        assert!(view.modal.is_none());
    });
}

#[gpui_kit::test]
fn installed_list_headers_and_values_stay_left_aligned(cx: &mut TestAppContext) {
    let table = AppTable::new(Locale::En);
    cx.update(|cx| {
        let columns: Vec<_> = (0..table.columns_count(cx))
            .map(|column| table.column(column, cx))
            .collect();
        assert_eq!(columns.len(), 5);
        assert_eq!(columns[3].key.as_ref(), "size");
        for column in columns {
            assert_eq!(
                column.align,
                TextAlign::Left,
                "{} must keep its header and values anchored at the left edge",
                column.key
            );
        }
    });
}

#[gpui_kit::test]
fn dragging_column_dividers_adjusts_both_adjacent_columns(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
    cx.update(|window, cx| window.render_frame(cx));

    let widths = |view: &gpui_kit::Entity<InventoryView>, cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, cx| {
            std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
        })
    };
    let headers = |cx: &mut gpui_kit::VisualTestContext| -> [gpui_kit::Bounds<Pixels>; 5] {
        cx.update(|window, _| {
            std::array::from_fn(|column| window.find(("col-header", column)).bounds())
        })
    };
    let drag_edge =
        |cx: &mut gpui_kit::VisualTestContext, edge: gpui_kit::Bounds<Pixels>, delta: f32| {
            cx.update(|window, cx| {
                window.drag(
                    point(edge.origin.x + edge.size.width, edge.origin.y + px(10.)),
                    point(
                        edge.origin.x + edge.size.width + px(delta),
                        edge.origin.y + px(10.),
                    ),
                    cx,
                );
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
        };

    let before = widths(&view, cx);
    assert_eq!(before, [px(260.), px(180.), px(100.), px(92.), px(112.)]);

    let first_headers = headers(cx);
    drag_edge(cx, first_headers[2], 30.);
    let after_version_size = widths(&view, cx);
    assert_eq!(
        after_version_size,
        [px(260.), px(180.), px(120.), px(72.), px(112.)]
    );

    let second_headers = headers(cx);
    drag_edge(cx, second_headers[3], 30.);
    let after_size_date = widths(&view, cx);
    assert_eq!(
        after_size_date,
        [px(260.), px(180.), px(120.), px(96.), px(88.)]
    );
    assert_ne!(after_size_date[4], after_version_size[4]);

    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.column_widths.to_array(),
            [260, 180, 120, 96, 88]
        );
    });

    cx.update(|window, cx| {
        window.click("language-toggle", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
    cx.update(|window, cx| window.render_frame(cx));
    assert_eq!(widths(&view, cx), after_size_date);
}

#[gpui_kit::test]
fn divider_drag_moves_both_columns_before_release(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
    cx.update(|window, cx| window.render_frame(cx));

    let widths = |view: &gpui_kit::Entity<InventoryView>, cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, cx| {
            std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
        })
    };
    let edge = |cx: &mut gpui_kit::VisualTestContext, column: usize| {
        cx.update(|window, _| window.find(("col-header", column)).bounds())
    };
    let drag = |cx: &mut gpui_kit::VisualTestContext,
                boundary: Pixels,
                y: Pixels,
                start_x: Pixels,
                to_x: Pixels| {
        cx.update(|window, cx| {
            window.pointer_move(point(start_x, y), None, cx);
            window.pointer_down(point(start_x, y), MouseButton::Left, cx);
            let middle = start_x + (to_x - start_x) / 2.;
            window.pointer_move(point(middle, y), Some(MouseButton::Left), cx);
            window.pointer_move(point(to_x, y), Some(MouseButton::Left), cx);
        });
        boundary
    };

    assert_eq!(
        widths(&view, cx),
        [px(260.), px(180.), px(100.), px(92.), px(112.)]
    );
    let size_header = edge(cx, 3);
    let size_boundary = size_header.origin.x + size_header.size.width;
    let y = size_header.origin.y + px(10.);
    drag(cx, size_boundary, y, size_boundary, size_boundary + px(30.));
    assert_eq!(
        widths(&view, cx),
        [px(260.), px(180.), px(100.), px(116.), px(88.)],
        "Size and Install date follow the pointer while the button is held"
    );
    cx.update(|window, cx| {
        window.pointer_move(
            point(size_boundary + px(5.), y),
            Some(MouseButton::Left),
            cx,
        );
    });
    assert_eq!(
        widths(&view, cx),
        [px(260.), px(180.), px(100.), px(97.), px(107.)],
        "moving back restores both columns before release"
    );
    cx.update(|window, cx| {
        window.pointer_up(point(size_boundary + px(5.), y), MouseButton::Left, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.column_widths.to_array(),
            [260, 180, 100, 97, 107]
        );
    });

    view.update(cx, |view, cx| view.reset_column_widths(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let version_header = edge(cx, 2);
    let version_boundary = version_header.origin.x + version_header.size.width;
    let y = version_header.origin.y + px(10.);
    drag(
        cx,
        version_boundary,
        y,
        version_boundary,
        version_boundary + px(20.),
    );
    assert_eq!(
        widths(&view, cx),
        [px(260.), px(180.), px(120.), px(72.), px(112.)],
        "Version and Size follow the pointer while the button is held"
    );
    cx.update(|window, cx| {
        window.pointer_up(point(version_boundary + px(20.), y), MouseButton::Left, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.column_widths.to_array(),
            [260, 180, 120, 72, 112]
        );
    });

    for offset in [px(-3.), px(0.), px(3.)] {
        view.update(cx, |view, cx| view.reset_column_widths(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        let header = edge(cx, 3);
        let start_x = header.origin.x + header.size.width + offset;
        let y = header.origin.y + px(10.);
        cx.update(|window, cx| {
            window.pointer_move(point(start_x, y), None, cx);
            window.pointer_down(point(start_x, y), MouseButton::Left, cx);
            window.pointer_move(point(start_x - px(5.), y), Some(MouseButton::Left), cx);
            window.pointer_move(point(start_x - px(10.), y), Some(MouseButton::Left), cx);
        });
        assert_eq!(
            widths(&view, cx),
            [px(260.), px(180.), px(100.), px(82.), px(122.)],
            "dragging left at offset {offset:?} shrinks Size and grows Install date live"
        );
        cx.update(|window, cx| {
            window.pointer_up(point(start_x - px(10.), y), MouseButton::Left, cx);
        });
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn divider_drag_stops_when_the_neighbor_reaches_its_minimum(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(1248.), px(799.)));
    cx.update(|window, cx| window.render_frame(cx));

    let widths = |cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, cx| {
            std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
        })
    };
    let drag_right = |cx: &mut gpui_kit::VisualTestContext, column: usize, distance: f32| {
        let header = cx.update(|window, _| window.find(("col-header", column)).bounds());
        let boundary = header.origin.x + header.size.width;
        let y = header.origin.y + px(10.);
        cx.update(|window, cx| {
            window.pointer_move(point(boundary, y), None, cx);
            window.pointer_down(point(boundary, y), MouseButton::Left, cx);
            let target = boundary + px(distance);
            window.pointer_move(
                point(boundary + px(distance / 2.), y),
                Some(MouseButton::Left),
                cx,
            );
            window.pointer_move(point(target, y), Some(MouseButton::Left), cx);
        });
        point(boundary + px(distance), y)
    };

    let end = drag_right(cx, 3, 100.);
    assert_eq!(
        widths(cx),
        [px(260.), px(180.), px(100.), px(116.), px(88.)],
        "Size stops at 116 when Install date reaches its 88px minimum"
    );
    cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.settings.column_widths.to_array(),
            [260, 180, 100, 116, 88]
        );
    });

    let end = drag_right(cx, 3, 40.);
    assert_eq!(
        widths(cx),
        [px(260.), px(180.), px(100.), px(116.), px(88.)],
        "dragging past the minimum does not grow Size into unused width"
    );
    cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
    cx.run_until_parked();

    view.update(cx, |view, cx| view.reset_column_widths(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let end = drag_right(cx, 2, 100.);
    assert_eq!(
        widths(cx),
        [px(260.), px(180.), px(120.), px(72.), px(112.)],
        "Version stops at 120 when Size reaches its 72px minimum"
    );
    cx.update(|window, cx| window.pointer_up(end, MouseButton::Left, cx));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn column_resize_keeps_unrelated_columns_across_locales_and_scales(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];

    for locale_round in 0..2 {
        if locale_round == 1 {
            cx.update(|window, cx| {
                window.click("language-toggle", cx);
                window.render_frame(cx);
            });
            cx.run_until_parked();
            view.read_with(cx, |view, _| assert_eq!(view.locale, Locale::ZhCn));
        }
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|_, cx| {
                view.update(cx, |view, cx| view.reset_column_widths(cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));

            let widths = |cx: &mut gpui_kit::VisualTestContext| {
                view.read_with(cx, |view, cx| {
                    std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
                })
            };
            let before = widths(cx);
            assert_eq!(
                before,
                [px(198.), px(130.), px(83.), px(80.), px(97.)],
                "fitted widths at {scale} in round {locale_round}"
            );

            let edge = cx.update(|window, _| window.find(("col-header", 0_usize)).bounds());
            cx.update(|window, cx| {
                window.drag(
                    point(edge.origin.x + edge.size.width, edge.origin.y + px(10.)),
                    point(
                        edge.origin.x + edge.size.width + px(20.),
                        edge.origin.y + px(10.),
                    ),
                    cx,
                );
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
            let after = widths(cx);
            assert_eq!(
                after,
                [px(218.), px(110.), px(83.), px(80.), px(97.)],
                "resized widths at {scale} in round {locale_round}"
            );
        }
    }
}

#[gpui_kit::test]
fn fitted_divider_drag_pairs_both_sides_at_every_scale(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    let handle = cx.windows()[0];

    let widths = |cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, cx| {
            std::array::from_fn(|column| view.table.read(cx).col_width(column).unwrap())
        })
    };

    for (index, scale) in [1.0_f32, 1.25, 1.5, 2.0].into_iter().enumerate() {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|_, cx| {
            view.update(cx, |view, cx| view.reset_column_widths(cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            widths(cx),
            [px(198.), px(130.), px(83.), px(80.), px(97.)],
            "fitted widths at {scale}"
        );

        let header = cx.update(|window, _| window.find(("col-header", 0_usize)).bounds());
        let offset = if index % 2 == 0 { px(-3.) } else { px(3.) };
        let from_x = header.origin.x + header.size.width + offset;
        let y = header.origin.y + px(10.);
        cx.update(|window, cx| {
            window.pointer_move(point(from_x, y), None, cx);
            window.pointer_down(point(from_x, y), MouseButton::Left, cx);
            window.pointer_move(point(from_x + px(10.), y), Some(MouseButton::Left), cx);
            window.pointer_move(point(from_x + px(20.), y), Some(MouseButton::Left), cx);
        });
        assert_eq!(
            widths(cx),
            [px(218.), px(110.), px(83.), px(80.), px(97.)],
            "fitted Name and Publisher follow the pointer at {scale}"
        );
        cx.update(|window, cx| {
            window.pointer_up(point(from_x + px(20.), y), MouseButton::Left, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            widths(cx),
            [px(218.), px(110.), px(83.), px(80.), px(97.)],
            "fitted widths stay paired after release at {scale}"
        );
        view.read_with(cx, |view, _| {
            assert_ne!(view.settings.column_widths, ColumnWidths::default());
        });
    }
}

fn owner_window_fixture() -> OwnerWindow {
    OwnerWindow::new(
        "Contoso Notes",
        4242,
        Some(PathBuf::from(r"C:\Program Files\Contoso\contoso.exe")),
    )
}

fn owner_match_fixture() -> OwnerMatch {
    OwnerMatch {
        app_id: "contoso".to_string(),
        app_name: "Contoso Editor".to_string(),
        version: Some("2.4.1".to_string()),
        publisher: Some("Contoso Labs".to_string()),
        evidence: OwnershipEvidence::RegisteredInstallLocation,
        detail: r"C:\Program Files\Contoso".to_string(),
        install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
    }
}

#[gpui_kit::test]
fn ownership_lookup_matches_a_path_and_opens_uninstall(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::path(r"C:\Program Files\Contoso\contoso.exe", false),
        matches: vec![owner_match_fixture()],
        orphan_name: Some("Contoso".to_string()),
        system_host: false,
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("find-owner", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipLookup { .. })));
    });
    cx.simulate_input(r"C:\Program Files\Contoso\contoso.exe");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-match-0").is_some());
        assert!(window.try_find("owner-match-uninstall-0").is_some());
        assert!(window.try_find("owner-orphan").is_none());
    });
    cx.update(|window, cx| {
        window.click("owner-match-uninstall-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            &view.modal,
            Some(Modal::UninstallConfirm { app, .. }) if app.id == "contoso"
        ));
    });
    assert!(
        actions
            .calls()
            .iter()
            .any(|call| call == r"owner_path:C:\Program Files\Contoso\contoso.exe")
    );
}

#[gpui_kit::test]
fn ownership_lookup_lists_open_windows_and_matches_selection(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let window_info = owner_window_fixture();
    actions.set_owner_windows(Ok(vec![window_info.clone()]));
    actions.set_owner_window_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::from_window(&window_info),
        matches: vec![OwnerMatch {
            evidence: OwnershipEvidence::NameMatch,
            detail: "contoso".to_string(),
            install_location: None,
            ..owner_match_fixture()
        }],
        orphan_name: None,
        system_host: false,
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("find-owner", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-windows-list").is_some());
        assert!(window.try_find("owner-window-0").is_some());
    });
    cx.update(|window, cx| {
        window.click("owner-window-0", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-match-0").is_some());
        assert!(window.try_find("owner-orphan").is_none());
    });
    assert!(
        actions
            .calls()
            .iter()
            .any(|call| call == "owner_window:4242")
    );
}

#[gpui_kit::test]
fn ownership_lookup_offers_orphan_scan_beside_weak_name_matches(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::path(r"C:\ProgramData\Contoso\cache.dat", false),
        matches: vec![OwnerMatch {
            evidence: OwnershipEvidence::NameMatch,
            detail: "Contoso".to_string(),
            install_location: None,
            ..owner_match_fixture()
        }],
        orphan_name: Some("Contoso".to_string()),
        system_host: false,
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("find-owner", cx);
        window.render_frame(cx);
    });
    cx.simulate_input(r"C:\ProgramData\Contoso\cache.dat");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-match-0").is_some());
        assert!(window.try_find("owner-orphan").is_some());
        assert!(window.try_find("owner-orphan-scan").is_some());
        assert!(window.try_find("owner-no-matches").is_none());
    });
}

#[gpui_kit::test]
fn ownership_lookup_offers_orphan_scan_for_unknown_path(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::path(r"C:\ProgramData\Contoso\cache.dat", false),
        matches: Vec::new(),
        orphan_name: Some("Contoso".to_string()),
        system_host: false,
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("find-owner", cx);
        window.render_frame(cx);
    });
    cx.simulate_input(r"C:\ProgramData\Contoso\cache.dat");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-no-matches").is_some());
        assert!(window.try_find("owner-orphan").is_some());
        assert!(window.try_find("owner-orphan-scan").is_some());
    });
    cx.update(|window, cx| {
        window.click("owner-orphan-scan", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::Leftovers { .. })));
    });
    assert!(
        actions
            .calls()
            .iter()
            .any(|call| call == "scan_target:Contoso")
    );
}

#[gpui_kit::test]
fn ownership_lookup_reports_empty_path_and_backend_errors(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_owner_windows(Err("window enumeration failed".to_string()));
    actions.set_owner_path_lookup(Err("cannot inspect path".to_string()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("find-owner", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        assert!(window.try_find("owner-windows-error").is_some());
        window.click("owner-path-submit", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::OwnershipLookup { error, busy, .. }) => {
            assert!(error.is_some());
            assert!(!busy);
        }
        _ => panic!("expected ownership lookup dialog"),
    });
    assert!(
        !actions
            .calls()
            .iter()
            .any(|call| call.starts_with("owner_path:")),
        "an empty path must not start a lookup"
    );
    cx.simulate_input(r"C:\Program Files\Contoso\missing.exe");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::OwnershipLookup { error, busy, .. }) => {
            assert_eq!(error.as_deref(), Some("cannot inspect path"));
            assert!(!busy);
        }
        _ => panic!("expected ownership lookup dialog after a backend error"),
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-lookup-error").is_some());
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
    });
}

fn appx_app(id: &str, name: &str) -> InstalledApp {
    let mut app = app(id, name);
    app.id = format!("appx:{id}_8wekyb3d8bbwe");
    app.version = Some("2.4.1.0".to_string());
    app.publisher = Some("Contoso Labs".to_string());
    app.source = AppSource::Appx {
        family_name: format!("{id}_8wekyb3d8bbwe"),
        full_name: format!("{id}_2.4.1.0_x64__8wekyb3d8bbwe"),
    };
    app.install_scope = InstallScope::CurrentUser;
    app
}

#[gpui_kit::test]
fn appx_app_offers_settings_management_instead_of_uninstall(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(vec![appx_app("Contoso.Notes", "Contoso Notes")]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("manage-appx").is_some());
        assert!(window.try_find("uninstall-app").is_none());
    });

    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.render_frame(cx));
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(
            view.modal.is_none(),
            "AppX apps must not open the uninstall confirmation"
        );
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "open_appx_management")
            .count(),
        1
    );

    cx.update(|window, cx| {
        window.click("manage-appx", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
    });
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|call| call.as_str() == "open_appx_management")
            .count(),
        2
    );
}

#[gpui_kit::test]
fn appx_management_failure_shows_an_outcome(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_open_appx_management(Err("shell unavailable".to_string()));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(vec![appx_app("Contoso.Notes", "Contoso Notes")]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        window.click("manage-appx", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        let outcome = view.tasks.outcome().expect("outcome");
        assert_eq!(outcome.tone, NoticeTone::Warning);
        assert_eq!(
            outcome.title,
            view.locale.strings().appx_manage_failed_title
        );
        assert!(outcome.body.contains("Contoso Notes"), "{}", outcome.body);
        assert!(
            outcome.body.contains("shell unavailable"),
            "{}",
            outcome.body
        );
    });
}

#[gpui_kit::test]
fn empty_post_uninstall_preview_does_not_park_review_strip_on_close(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::ZhCn,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    begin_uninstall(cx);
    run_uninstall(cx);
    view.read_with(cx, |view, cx| match &view.modal {
        Some(Modal::Leftovers { view: preview, .. }) => {
            assert!(preview.read(cx).session().preview().is_empty());
        }
        _ => panic!("expected empty leftover preview after uninstall"),
    });

    cx.update(|window, cx| {
        window.click("leftover-done", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(
            view.detached_review.is_none(),
            "closing an empty leftover preview must not park a detached review"
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_none());
    });
}

#[gpui_kit::test]
fn empty_post_uninstall_preview_does_not_park_review_strip_on_escape(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::ZhCn,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    begin_uninstall(cx);
    run_uninstall(cx);
    view.update_in(cx, |view, window, cx| {
        view.modal_focus.focus(window, cx);
    });
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(
            view.detached_review.is_none(),
            "dismissing an empty leftover preview with Escape must not park a detached review"
        );
    });
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_none());
    });
}

#[gpui_kit::test]
fn hidden_empty_scan_shows_info_outcome_without_review_strip(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.push_scan_result(Ok(leftover_session_filtered(|_| false)));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    view.update(cx, |view, cx| {
        view.surface_or_store_scan_result(
            "Contoso".to_string(),
            leftover_session_filtered(|_| false),
            false,
            LeftoverRescan::Target("Contoso".to_string()),
            cx,
        );
    });
    cx.update(|window, cx| window.render_frame(cx));

    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert!(view.detached_review.is_none());
        let outcome = view.tasks.outcome().expect("empty scan outcome");
        assert_eq!(outcome.tone, NoticeTone::Info);
        assert_eq!(outcome.title, view.locale.strings().leftover_empty_title);
        assert_eq!(outcome.action, None);
    });
    cx.update(|window, cx| {
        assert!(window.try_find("task-outcome-review").is_none());
        window.click("task-outcome-dismiss", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.detached_review.is_none());
    });
    cx.update(|window, _| {
        assert!(window.try_find("review-strip").is_none());
    });
}

#[gpui_kit::test]
fn locator_window_picker_handles_cancel_untitled_popup_reveal_and_association_scan(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    // Open Locator via Ctrl+L shortcut.
    cx.simulate_keystrokes("ctrl-l");
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipLookup { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-pick-window").is_some());
        assert!(window.try_find("owner-drop-zone").is_some());
    });

    // 1. User cancels picking (Esc / right-click): returns calmly without error.
    actions.set_pick_window_result(Ok(None));
    cx.update(|window, cx| {
        window.click("owner-pick-window", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::OwnershipLookup { error, busy, .. }) => {
            assert!(error.is_none());
            assert!(!busy);
        }
        _ => panic!("expected Locator modal after cancelled pick"),
    });

    // 2. User picks an untitled annoying popup with PE info & parent process.
    let popup_window = OwnerWindow {
        title: String::new(),
        process_id: 9012,
        executable: Some(PathBuf::from(r"C:\Program Files\AcmePop\pop.exe")),
        class_name: Some("AdPopupFrame".to_string()),
        pe_info: Some(unis_core::PeVersionInfo {
            company_name: Some("AcmeCorp".to_string()),
            product_name: Some("AcmePop".to_string()),
            file_description: None,
        }),
        parent_process: Some(unis_core::ParentProcessInfo {
            process_id: 4001,
            executable: Some(PathBuf::from(r"C:\Program Files\AcmePop\updater.exe")),
        }),
        access_limited: false,
    };
    actions.set_pick_window_result(Ok(Some(OwnershipLookup {
        observation: OwnerObservation::from_window(&popup_window),
        matches: Vec::new(),
        orphan_name: Some("AcmePop".to_string()),
        system_host: false,
    })));
    cx.update(|window, cx| {
        window.click("owner-pick-window", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
    });
    cx.update(|window, _| {
        assert!(window.try_find("owner-pe-info").is_some());
        assert!(window.try_find("owner-parent-process").is_some());
        assert!(window.try_find("owner-reveal-location").is_some());
        assert!(window.try_find("owner-scan-associations").is_some());
        assert!(window.try_find("owner-system-host-notice").is_none());
    });

    // 3. Reveal in Explorer (success, then error displayed inline).
    cx.update(|window, cx| {
        window.click("owner-reveal-location", cx);
    });
    cx.run_until_parked();
    assert!(
        actions
            .calls()
            .iter()
            .any(|c| c == r"reveal:C:\Program Files\AcmePop\pop.exe")
    );
    actions.set_reveal_result(Err("Explorer unavailable".to_string()));
    cx.update(|window, cx| {
        window.click("owner-reveal-location", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-reveal-error").is_some());
    });

    // 4. Launch full association scan -> opens fresh Leftovers -> Clean goes straight to CleanupConfirm!
    cx.update(|window, cx| {
        window.click("owner-scan-associations", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::Leftovers {
                freshness: ReviewFreshness::Fresh,
                ..
            })
        ));
    });
    assert!(
        actions
            .calls()
            .iter()
            .any(|c| c == r"scan_associated:C:\Program Files\AcmePop\pop.exe")
    );

    open_cleanup_confirm(cx);
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::CleanupConfirm { .. })));
    });
    assert!(
        !actions.calls().iter().any(|c| c == "verify_selected"),
        "fresh association scan goes straight to CleanupConfirm without redundant rescan"
    );
}

#[gpui_kit::test]
fn external_shortcut_drop_handles_valid_broken_multi_and_system_host(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::ZhCn,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    // 1. Drop valid .lnk matching an installed app.
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::shortcut(
            unis_core::ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Contoso.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Contoso\contoso.exe")),
                arguments: Some("--tray".to_string()),
                working_dir: Some(PathBuf::from(r"C:\Program Files\Contoso")),
                target_exists: true,
            },
            Some(unis_core::PeVersionInfo {
                company_name: Some("Contoso Labs".to_string()),
                product_name: Some("Contoso Editor".to_string()),
                file_description: None,
            }),
        ),
        matches: vec![owner_match_fixture()],
        orphan_name: Some("Contoso Editor".to_string()),
        system_host: false,
    }));
    view.update_in(cx, |view, window, cx| {
        view.handle_external_drop(
            &[PathBuf::from(r"C:\Users\Contoso\Desktop\Contoso.lnk")],
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-match-0").is_some());
        assert!(window.try_find("owner-match-scan-0").is_some());
        assert!(window.try_find("owner-match-uninstall-0").is_some());
        assert!(window.try_find("owner-shortcut-missing").is_none());
        assert!(window.try_find("owner-drop-notice").is_none());
    });

    // 2. Drop multiple paths with a broken shortcut -> shows multi-drop notice & broken badge.
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::shortcut(
            unis_core::ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Ghost.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Ghost\ghost.exe")),
                arguments: None,
                working_dir: None,
                target_exists: false,
            },
            None,
        ),
        matches: Vec::new(),
        orphan_name: Some("Ghost".to_string()),
        system_host: false,
    }));
    view.update_in(cx, |view, window, cx| {
        view.handle_external_drop(
            &[
                PathBuf::from(r"C:\Users\Contoso\Desktop\Ghost.lnk"),
                PathBuf::from(r"C:\Users\Contoso\Desktop\Second.lnk"),
            ],
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-drop-notice").is_some());
        assert!(window.try_find("owner-shortcut-missing").is_some());
        assert!(window.try_find("owner-scan-associations").is_some());
    });

    // 3. Drop a Windows system host -> shows warning and hides all scan actions.
    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::path(r"C:\Windows\System32\rundll32.exe", false),
        matches: Vec::new(),
        orphan_name: None,
        system_host: true,
    }));
    view.update_in(cx, |view, window, cx| {
        view.handle_external_drop(
            &[PathBuf::from(r"C:\Windows\System32\rundll32.exe")],
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("owner-system-host-notice").is_some());
        assert!(window.try_find("owner-scan-associations").is_none());
        assert!(window.try_find("owner-orphan").is_none());
        assert!(window.try_find("owner-reveal-location").is_some());
    });
}

#[gpui_kit::test]
fn locator_window_list_filters_untitled_popups_and_fits_scales_themes_and_locales(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let titled = owner_window_fixture();
    let untitled_popup = OwnerWindow {
        title: String::new(),
        process_id: 7777,
        executable: Some(PathBuf::from(r"C:\Program Files\PromoTool\promo.exe")),
        class_name: Some("PromoPopupClass".to_string()),
        pe_info: None,
        parent_process: None,
        access_limited: false,
    };
    actions.set_owner_windows(Ok(vec![titled, untitled_popup.clone()]));
    actions.set_owner_window_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::from_window(&untitled_popup),
        matches: Vec::new(),
        orphan_name: Some("PromoTool".to_string()),
        system_host: false,
    }));

    for locale in [Locale::ZhCn, Locale::En] {
        let (view, cx) =
            open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions.clone(), locale);
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        cx.update(|window, cx| {
            window.click("find-owner", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));

        for (theme_pref, scale) in [
            (ThemePreference::Light, 1.0_f32),
            (ThemePreference::Dark, 1.25_f32),
            (ThemePreference::Light, 1.5_f32),
            (ThemePreference::Dark, 2.0_f32),
        ] {
            view.update_in(cx, |view, window, cx| {
                view.set_theme_preference(theme_pref, window, cx);
                view.capture_viewport = Some(size(px(900.), px(560.)));
            });
            cx.update(|window, cx| {
                window.set_rem_size(px(16. * scale));
                window.render_frame(cx);
                assert!(window.try_find("owner-pick-window").is_some());
                assert!(window.try_find("owner-dialog-cancel").is_some());
            });
        }

        // Filter window list to only the untitled popup and open its inspection result.
        view.update_in(cx, |view, window, cx| {
            if let Some(Modal::OwnershipLookup { window_filter, .. }) = &view.modal {
                window_filter.update(cx, |input, cx| {
                    input.set_value("PromoPopup", window, cx);
                });
            }
        });
        cx.update(|window, cx| {
            window.set_rem_size(px(16.));
            window.render_frame(cx);
            assert!(window.try_find("owner-window-0").is_some());
            assert!(window.try_find("owner-window-1").is_none());
            window.click("owner-window-0", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("owner-pick-again").is_some());
            assert!(window.try_find("owner-result-close").is_some());
            assert!(window.try_find("owner-scan-associations").is_some());
        });
    }
}

#[gpui_kit::test]
fn dropping_file_while_review_is_open_parks_review_instead_of_discarding_it(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    open_scan_from_cleanup_page(cx);
    submit_manual_scan(cx, "Contoso");
    view.read_with(cx, |view, _| {
        assert!(view.cleanup_leftover_review.is_some());
        assert!(view.modal.is_none());
        assert!(view.detached_review.is_none());
    });

    actions.set_owner_path_lookup(Ok(OwnershipLookup {
        observation: OwnerObservation::path(r"C:\Program Files\Fabrikam\app.exe", false),
        matches: Vec::new(),
        orphan_name: Some("Fabrikam".to_string()),
        system_host: false,
    }));
    view.update_in(cx, |view, window, cx| {
        view.handle_external_drop(
            &[PathBuf::from(r"C:\Program Files\Fabrikam\app.exe")],
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::OwnershipResult { .. })));
        assert!(
            view.detached_review.is_some(),
            "dropping a shortcut while reviewing leftovers must park the active review"
        );
    });
}

#[gpui_kit::test]
fn backing_out_of_cached_cleanup_confirm_re_verifies_newly_checked_cached_items(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    actions.set_scan_result(Ok(global_leftover_session()));
    let (_view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    // Initial global scan -> check item 0 -> close -> reopen from cache.
    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&_view, cx);
    reveal_leftover_items(cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("leftover-item-0", cx);
        window.render_frame(cx);
    });
    close_leftover_preview(cx);

    open_scan_from_cleanup_page(cx);
    cx.update(|window, cx| window.click("scan-global", cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    expand_leftover_apps(&_view, cx);
    reveal_leftover_items(cx);

    // First Clean click verifies selected item 0 (item 1 remains unselected & unverified).
    open_cleanup_confirm(cx);
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|c| c.as_str() == "verify_selected")
            .count(),
        1
    );

    // User backs out, checks previously unverified item 1, and clicks Clean again.
    cx.update(|window, cx| {
        window.click("leftover-cleanup-back", cx);
        window.render_frame(cx);
    });
    reveal_leftover_items(cx);
    cx.update(|window, cx| {
        window.click("leftover-item-1", cx);
        window.render_frame(cx);
    });
    open_cleanup_confirm(cx);
    assert_eq!(
        actions
            .calls()
            .iter()
            .filter(|c| c.as_str() == "verify_selected")
            .count(),
        2,
        "selecting another unverified item from a cached review must trigger fast verification"
    );
}

#[gpui_kit::test]
fn settings_category_rail_search_and_new_preferences_work(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    tall_settings_window(cx);
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });

    // Toggle details pane off in General and confirm details pane disappears on Software tab.
    cx.update(|window, cx| {
        window.click("settings-details-visible", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|s| s.details_pane_visible),
        Some(false)
    );
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("details-pane").is_none(),
            "hiding details pane removes it from the workspace"
        );
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });

    // Navigate across Uninstall, Safety, Diagnostics, and About categories.
    cx.update(|window, cx| {
        window.click("settings-cat-uninstall", cx);
        window.render_frame(cx);
        window.click("settings-auto-scan", cx);
        window.click("settings-default-backup", cx);
        window.click("settings-timeout-60", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("settings saved");
    assert!(!saved.auto_scan_after_uninstall);
    assert!(!saved.default_backup_before_cleanup);
    assert_eq!(saved.uninstall_timeout_secs, 3600);

    cx.update(|window, cx| {
        window.click("settings-cat-safety", cx);
        window.render_frame(cx);
        window.click("settings-hr-system-components", cx);
        window.click("settings-hr-appx-removal", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("safety saved");
    assert!(saved.high_risk.allow_system_components);
    assert!(saved.high_risk.allow_appx_removal);

    cx.update(|window, cx| {
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
        window.click("settings-channel-rc", cx);
        window.click("settings-update-route-ghfast", cx);
        window.render_frame(cx);
        window.click("settings-cat-diagnostics", cx);
        window.render_frame(cx);
        window.click("settings-force-warp", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("updates saved");
    assert_eq!(saved.updates.channel, unis_core::UpdateChannel::Rc);
    assert_eq!(
        saved.updates.mirror_or_proxy.as_deref(),
        Some("https://ghfast.top/")
    );
    assert!(saved.diagnostics.force_software_rendering);

    // Live search filters across categories and reports empty state when unmatched.
    cx.update(|window, cx| {
        let input = view.read(cx).settings_search.clone();
        input.update(cx, |state, cx| state.set_value("WARP", window, cx));
        window.render_frame(cx);
        assert!(window.try_find("settings-force-warp").is_some());
        assert!(window.try_find("settings-language-en").is_none());

        input.update(cx, |state, cx| {
            state.set_value("zzzz-no-such-setting", window, cx)
        });
        window.render_frame(cx);
        assert!(window.try_find("settings-no-matches").is_some());
    });
}

#[gpui_kit::test]
fn details_pane_toggle_animates_width_and_fade_then_settles(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Full,
        ..UiSettings::default()
    }));
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    let (started_at, full_width) = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let now = cx.background_executor().now();
            let width = f32::from(view.settings.details_pane_width);
            view.set_details_pane_visible(false, window, cx);
            (now, width)
        })
    });
    let (mid_width, mid_opacity) = view.update(cx, |view, _| {
        view.details_pane_frame(
            started_at + Duration::from_millis(110),
            EffectiveMotion::Full,
        )
        .expect("closing pane stays mounted mid-transition")
    });
    assert!(mid_width > 0.0 && mid_width < full_width);
    assert!(mid_opacity > 0.0 && mid_opacity < 1.0);
    let finished = view.update(cx, |view, _| {
        view.details_pane_frame(
            started_at + Duration::from_millis(220),
            EffectiveMotion::Full,
        )
    });
    assert!(finished.is_none());
    view.read_with(cx, |view, _| assert!(view.details_motion.is_none()));

    let reduced_backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Reduced,
        ..UiSettings::default()
    }));
    let (reduced, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        reduced_backend,
    );
    cx.run_until_parked();
    let (started_at, reduced_width) = cx.update(|window, cx| {
        reduced.update(cx, |view, cx| {
            let now = cx.background_executor().now();
            let width = f32::from(view.settings.details_pane_width);
            view.set_details_pane_visible(false, window, cx);
            (now, width)
        })
    });
    let (width, opacity) = reduced.update(cx, |view, _| {
        view.details_pane_frame(
            started_at + Duration::from_millis(60),
            EffectiveMotion::Reduced,
        )
        .expect("reduced motion fades without reflow")
    });
    assert_eq!(width, reduced_width);
    assert!(opacity > 0.0 && opacity < 1.0);

    let off_backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        motion: MotionPreference::Off,
        ..UiSettings::default()
    }));
    let (off, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        off_backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        off.update(cx, |view, cx| {
            view.set_details_pane_visible(false, window, cx);
            assert!(view.details_motion.is_none());
        });
    });
}

#[gpui_kit::test]
fn about_page_disclosures_and_self_uninstall_flow(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (_view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    tall_settings_window(cx);
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-about-hero").is_some());
        assert!(window.try_find("settings-about-changelog-body").is_none());
        assert!(window.try_find("settings-about-licenses-body").is_none());

        window.click("settings-about-whats-new", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-about-changelog-body").is_some());

        window.click("settings-about-licenses", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-about-licenses-body").is_some());

        window.click("settings-self-uninstall", cx);
        window.render_frame(cx);
        assert!(window.try_find("self-uninstall-confirm").is_some());
        window.click("self-uninstall-confirm", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(actions.calls().contains(&"self_uninstall".to_string()));
}

#[gpui_kit::test]
fn installer_source_filters_are_only_offered_where_they_apply(cx: &mut TestAppContext) {
    let mut apps = fixture_apps();
    let mut store = app("store-contoso", "Contoso Notes");
    store.source = AppSource::Appx {
        family_name: "Contoso.Notes_8wekyb3d8bbwe".to_string(),
        full_name: "Contoso.Notes_1.0.0.0_x64__8wekyb3d8bbwe".to_string(),
    };
    apps.push(store);
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(apps),
        Arc::new(FakeActions::new()),
        Locale::En,
        Arc::new(MemorySettingsBackend::default()),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        assert!(window.try_find("filter-chip-msi").is_some());
        assert!(window.try_find("filter-chip-exe").is_some());
        window.click("filter-chip-msi", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.filter.quick, unis_core::QuickFilter::MsiOnly);
    });

    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
        assert!(window.try_find("filter-chip-msi").is_none());
        assert!(window.try_find("filter-chip-exe").is_none());
        assert!(window.try_find("clear-quick-filter").is_none());
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.filter.quick, unis_core::QuickFilter::All);
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 1);
    });

    for page in ["nav-system-components", "nav-updates"] {
        cx.update(|window, cx| {
            window.click(page, cx);
            window.render_frame(cx);
            assert!(window.try_find("filter-chip-msi").is_some());
            assert!(window.try_find("filter-chip-exe").is_some());
        });
    }
}

#[gpui_kit::test]
fn daily_ux_quick_filters_export_context_menu_columns_and_integration(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    // Quick filters narrow rows cleanly; the contextual clear action restores
    // the unfiltered list without a permanent All chip.
    cx.update(|window, cx| {
        window.click("filter-chip-user", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 1);
    });
    cx.update(|window, cx| {
        assert!(window.try_find("clear-quick-filter").is_some());
        window.click("clear-quick-filter", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });
    cx.update(|window, cx| {
        window.click("filter-chip-user", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 1);
    });
    cx.update(|window, cx| {
        window.click("filter-chip-user", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().rows_count(cx), 2);
    });

    // Export CSV and JSON invoke AppActions::export_inventory.
    cx.update(|window, cx| {
        window.click("export-csv", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(actions.calls().iter().any(|c| c == "export:csv:2"));

    cx.update(|window, cx| {
        window.click("export-json", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(actions.calls().iter().any(|c| c == "export:json:2"));

    // Details quick actions open folder & registry editor (select Contoso which has an install folder).
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.table
                .update(cx, |table, cx| table.set_selected_row(0, cx));
        });
        window.render_frame(cx);
        window.click("details-open-folder", cx);
        window.click("details-open-regedit", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(actions.calls().iter().any(|c| c.starts_with("reveal:")));
    assert!(
        actions
            .calls()
            .iter()
            .any(|c| c.starts_with("open_regedit:"))
    );

    // Context menu opens and can add an app to exclusions.
    cx.update(|window, cx| {
        let app = fixture_apps().remove(0);
        view.update(cx, |view, cx| {
            view.open_app_context_menu(app, point(px(120.), px(180.)), cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("app-context-menu").is_some());
        window.click("ctx-exclude-app", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        backend.last_saved().map(|s| s.exclusions.app_ids.len()),
        Some(1)
    );

    // Shortcuts modal opens from quick-filter bar and closes on close button.
    cx.update(|window, cx| {
        window.click("open-shortcuts", cx);
        window.render_frame(cx);
        assert!(window.try_find("shortcuts-modal").is_some());
        window.click("shortcuts-close", cx);
        window.render_frame(cx);
        assert!(window.try_find("shortcuts-modal").is_none());
    });

    // Visible columns toggle updates live table column count.
    tall_settings_window(cx);
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-col-publisher", cx);
        window.click("settings-col-install-date", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.table.read(cx).delegate().columns_count(cx), 3);
    });

    // Windows integration toggles invoke AppActions hooks.
    cx.update(|window, cx| {
        window.click("settings-cat-safety", cx);
        window.render_frame(cx);
        window.click("settings-cli-path", cx);
        window.click("settings-explorer-menu", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(actions.calls().contains(&"cli_path:true".to_string()));
    assert!(actions.calls().contains(&"explorer_menu:true".to_string()));
}

#[gpui_kit::test]
fn backups_modal_shows_retention_notice_for_old_backups(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (_view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.click("open-backups", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Fixture backups use created_at_unix = 1700000000 (2023), older than default 30d retention.
        assert!(
            window.try_find("backups-retention-notice").is_some(),
            "old backups trigger the quarantine review notice"
        );
    });
}

#[gpui_kit::test]
fn m8_batch_uninstall_appx_opt_in_and_reappearance_flows_work(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        high_risk: unis_core::HighRiskSettings {
            allow_appx_removal: true,
            ..unis_core::HighRiskSettings::default()
        },
        ..UiSettings::default()
    }));
    let mut apps = fixture_apps();
    apps.push(InstalledApp {
        id: "appx:Contoso.Store_abc".to_string(),
        name: "Contoso Store".to_string(),
        version: Some("1.0.0.0".to_string()),
        publisher: Some("Contoso".to_string()),
        install_location: None,
        display_icon: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: None,
        source: AppSource::Appx {
            family_name: "Contoso.Store_abc".to_string(),
            full_name: "Contoso.Store_1.0.0.0_x64__abc".to_string(),
        },
        install_scope: InstallScope::CurrentUser,
        system_component: false,
        is_update: false,
    });
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::sequence([Ok(apps.clone()), Ok(apps.clone()), Ok(apps.clone())]),
        actions.clone(),
        Locale::En,
        backend.clone(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    // 1. Enqueue two desktop apps into batch queue and run sequential batch uninstall.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.enqueue_batch_uninstall(apps[0].clone(), cx);
            view.enqueue_batch_uninstall(apps[1].clone(), cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("batch-queue-bar").is_some());
        window.click("batch-start", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.batch_queue.is_empty());
        let outcome = view.tasks.outcome().expect("batch outcome");
        assert_eq!(outcome.title, "Batch uninstall complete");
    });

    // 2. Store app shows in-app Remove package button when allow_appx_removal is on.
    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
        assert!(window.try_find("details-remove-appx").is_some());
        window.click("details-remove-appx", cx);
        window.render_frame(cx);
        assert!(window.try_find("appx-remove-confirm-modal").is_some());
        window.click("appx-remove-confirm", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(
        actions
            .calls()
            .contains(&"remove_appx:Contoso.Store_1.0.0.0_x64__abc".to_string())
    );

    // 3. Reappearance banner surfaces previously removed app and persists dismissal.
    cx.update(|window, cx| {
        window.click("nav-software", cx);
        window.render_frame(cx);
        view.update(cx, |view, cx| {
            view.history.history.push(
                1_700_000_000,
                HistoryKind::Uninstall {
                    app_id: apps[0].id.clone(),
                    app_name: apps[0].name.clone(),
                    receipt: Some(UninstallReceipt {
                        app_id: apps[0].id.clone(),
                        app_name: apps[0].name.clone(),
                        install_location: None,
                        outcome: ExitOutcome::Success,
                        exit_code: Some(0),
                        elevated: false,
                        process_left_running: false,
                        verification: UninstallVerification {
                            state: RemovalState::ConfirmedRemoved,
                            registration_present: Some(false),
                            installation_present: Some(false),
                        },
                        cleanup: unis_core::CleanupReceipt::default(),
                        irreversible_changes: Vec::new(),
                    }),
                    error: None,
                    rechecked_at: None,
                },
            );
            view.recompute_intelligence_caches();
            cx.notify();
        });
        window.render_frame(cx);
        assert!(window.try_find("reappearance-banner").is_some());
        window.click("reappearance-dismiss-0", cx);
        window.render_frame(cx);
        assert!(window.try_find("reappearance-banner").is_none());
    });
    cx.run_until_parked();
    assert_eq!(
        backend
            .last_saved()
            .map(|s| s.intelligence.dismissed_reappearances.len()),
        Some(1)
    );
}

#[gpui_kit::test]
fn m9_diagnostic_report_composer_generates_scrubbed_preview_and_copies(cx: &mut TestAppContext) {
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        Arc::new(MemorySettingsBackend::default()),
    );
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-cat-diagnostics", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-diag-generate").is_some());
        assert!(window.try_find("settings-diag-preview").is_none());
        window.click("settings-diag-generate", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-diag-preview").is_some());
        assert!(window.try_find("settings-diag-copy").is_some());
        assert!(window.try_find("settings-diag-save").is_some());
        window.click("settings-diag-copy", cx);
        window.render_frame(cx);
    });
    let preview = view.read_with(cx, |view, _| view.diagnostic_preview.clone());
    let report = preview.expect("diagnostic report generated");
    assert!(report.markdown.contains("unis Diagnostic Report"));
    assert!(report.github_issue_url.starts_with("https://github.com/"));
}

#[gpui_kit::test]
fn m10_update_check_and_traditional_chinese_locale_switching_work(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-language-zh-tw", cx);
        window.render_frame(cx);
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
        view.update(cx, |view, cx| {
            view.update_proxy_input.update(cx, |input, cx| {
                input.set_value("http://127.0.0.1:7890", window, cx);
            });
        });
        window.render_frame(cx);
        window.click("settings-update-proxy-apply", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings-check-updates").is_some());
        window.click("settings-check-updates", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("settings-update-result").is_some());
    });
    assert_eq!(view.read_with(cx, |v, _| v.locale), Locale::ZhTw);
    assert_eq!(
        backend.last_saved().and_then(|s| s.language),
        Some(AppLanguage::ZhTw)
    );
    assert_eq!(
        backend
            .last_saved()
            .and_then(|settings| settings.updates.proxy),
        Some("http://127.0.0.1:7890".to_string())
    );
    assert_eq!(
        backend
            .last_saved()
            .and_then(|settings| settings.updates.mirror_or_proxy),
        None
    );
}

#[gpui_kit::test]
fn update_route_and_network_proxy_can_be_saved_together(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        Arc::new(FakeActions::new()),
        Locale::En,
        backend.clone(),
    );
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
        window.click("settings-update-route-ghfast", cx);
        window.render_frame(cx);
        view.update(cx, |view, cx| {
            view.update_proxy_input.update(cx, |input, cx| {
                input.set_value("http://127.0.0.1:7890", window, cx);
            });
        });
        window.render_frame(cx);
        window.click("settings-update-proxy-apply", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("update settings saved");
    assert_eq!(
        saved.updates.mirror_or_proxy.as_deref(),
        Some("https://ghfast.top/")
    );
    assert_eq!(
        saved.updates.proxy.as_deref(),
        Some("http://127.0.0.1:7890")
    );

    cx.update(|window, cx| {
        window.click("settings-update-proxy-clear", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let cleared = backend.last_saved().expect("cleared proxy saved");
    assert_eq!(
        cleared.updates.mirror_or_proxy.as_deref(),
        Some("https://ghfast.top/")
    );
    assert_eq!(cleared.updates.proxy, None);
}

#[gpui_kit::test]
fn m12_sweep_runtimes_portable_and_cache_slimming_flows_work(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::with_settings(UiSettings {
        portable_roots: vec![r"D:\PortableTools".to_string()],
        ..UiSettings::default()
    }));
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
        backend.clone(),
    );

    // 1. Details pane shows Slim cache button and opens preview notice.
    cx.update(|window, cx| {
        assert!(window.try_find("details-slim-cache").is_some());
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("modal-ok").is_some());
        window.click("modal-ok", cx);
        window.render_frame(cx);
    });

    // 2. Cleanup uses one workspace with independent leftover, broken-reference,
    // and runtime sub-pages.
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-page").is_some());
        assert!(window.try_find("cleanup-scan-card").is_some());
        assert!(window.try_find("scan-global").is_some());
        assert!(window.try_find("cleanup-exact-toggle").is_some());
        assert!(window.try_find("scan-target-input").is_none());
        assert!(window.try_find("cleanup-broken-card").is_none());
        assert!(window.try_find("cleanup-runtimes-card").is_none());
        window.click("cleanup-section-broken", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-card").is_some());
        assert!(window.try_find("cleanup-scan-card").is_none());
        window.click("cleanup-firewall", cx);
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("cleanup-sweep-result").is_some());
        assert!(window.try_find("cleanup-broken-item-0").is_some());
        assert!(window.try_find("cleanup-broken-item-1").is_some());
        assert!(window.try_find("cleanup-broken-skipped-item-0").is_none());
        window.click("cleanup-broken-skipped-toggle", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-skipped-item-0").is_some());
        window.click("cleanup-broken-skipped-toggle", cx);
        window.render_frame(cx);
    });
    settle_cleanup_motion(cx);
    cx.update(|window, cx| {
        assert!(window.try_find("cleanup-broken-skipped-item-0").is_none());
        assert!(window.try_find("cleanup-broken-empty").is_none());
        assert!(
            window.find("cleanup-broken-result").bounds().size.height > px(120.),
            "the broken-reference list should use the available workspace"
        );
        assert!(
            window
                .find("cleanup-broken-skipped-result")
                .bounds()
                .size
                .height
                < px(160.),
            "the skipped-reference panel remains compact"
        );
        // Changing a scan option keeps the report and marks it stale.
        window.click("cleanup-skip-offline", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-sweep-result").is_some());
        assert!(window.try_find("cleanup-broken-stale").is_some());
        assert!(window.try_find("cleanup-scan-broken").is_some());
        window.click("cleanup-skip-offline", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-stale").is_none());
        // Re-run the scan so the report and its per-item actions exist again.
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-item-0").is_some());
        window.click("cleanup-broken-open-registry-0", cx);
        window.click("cleanup-section-runtimes", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-runtimes", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("cleanup-runtimes-result").is_some());
        assert!(window.try_find("cleanup-runtime-item-0").is_some());
        assert!(window.try_find("cleanup-runtime-item-1").is_some());
        assert!(window.try_find("cleanup-locate-0").is_some());
        assert!(window.try_find("cleanup-locate-1").is_none());
        assert!(
            window.find("cleanup-runtimes-result").bounds().size.height > px(120.),
            "the runtime list should use the available workspace"
        );
        window.click("cleanup-locate-0", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Software);
        assert_eq!(view.selected_id.as_deref(), Some("contoso"));
    });
    let calls = actions.calls();
    assert!(calls.contains(&"scan_broken_refs:true:true".to_string()));
    assert!(calls.contains(&"analyze_shared_runtimes:4".to_string()));
    assert!(
        calls.contains(&r"open_regedit:HKEY_CURRENT_USER\Environment".to_string()),
        "registry jump should target the PATH key, got {calls:?}"
    );

    // 3. Settings no longer hosts the audit tools; portable roots still work there.
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.settings_search
                .update(cx, |s, cx| s.set_value("404", window, cx));
        });
        window.render_frame(cx);
        assert!(window.try_find("settings-no-matches").is_some());
        assert!(window.try_find("settings-run-sweep").is_none());
        assert!(window.try_find("settings-run-runtimes").is_none());
        view.update(cx, |v, cx| {
            v.settings_search
                .update(cx, |s, cx| s.set_value("portable", window, cx));
        });
        window.render_frame(cx);
        assert!(window.try_find("settings-portable-remove-0").is_some());
        window.click("settings-portable-remove-0", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    assert!(
        backend
            .last_saved()
            .is_some_and(|settings| settings.portable_roots.is_empty())
    );
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.portable_root_input.update(cx, |input, cx| {
                input.set_value(r"D:\PortableApps", window, cx);
            });
        });
        window.render_frame(cx);
        window.click("settings-portable-add", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let saved = backend.last_saved().expect("saved settings");
    assert!(saved.intelligence.sweep_include_firewall_rules);
    assert_eq!(saved.portable_roots, vec![r"D:\PortableApps".to_string()]);
}

#[gpui_kit::test]
fn cleanup_page_fits_at_supported_scales_and_both_languages(cx: &mut TestAppContext) {
    let backend = Arc::new(MemorySettingsBackend::default());
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_settings(
        cx,
        FakeSource::ok(fixture_apps()),
        actions,
        Locale::En,
        backend,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        window.click("cleanup-section-broken", cx);
        window.render_frame(cx);
        window.click("cleanup-firewall", cx);
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("cleanup-section-runtimes", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-runtimes", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();

    let handle = cx.windows()[0];
    for (locale_id, expected_locale) in [
        ("settings-language-en", Locale::En),
        ("settings-language-zh", Locale::ZhCn),
    ] {
        cx.update(|window, cx| {
            window.click("nav-settings", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(locale_id, cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.locale, expected_locale));
        cx.update(|window, cx| {
            window.click("nav-cleanup", cx);
            window.render_frame(cx);
        });
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        });

        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            cx.simulate_window_scale_factor_change(handle, scale);
            cx.simulate_window_resize(handle, size(px(900.), px(560.)));
            cx.update(|window, cx| {
                window.render_frame(cx);
                window.click("cleanup-section-leftovers", cx);
            });
            settle_cleanup_motion(cx);
            cx.update(|window, cx| {
                window.render_frame(cx);
                if window.try_find("scan-target-input").is_none() {
                    window.click("cleanup-exact-toggle", cx);
                    window.render_frame(cx);
                }
                assert_cleanup_controls_visible(
                    window,
                    &[
                        "cleanup-scan-card",
                        "cleanup-exact-toggle",
                        "scan-global",
                        "scan-target-input",
                        "cleanup-scan-exact",
                        "cleanup-leftover-result",
                    ],
                    scale,
                );
                window.click("cleanup-section-broken", cx);
            });
            settle_cleanup_motion(cx);
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_cleanup_controls_visible(
                    window,
                    &[
                        "cleanup-broken-card",
                        "cleanup-scan-broken",
                        "cleanup-firewall",
                        "cleanup-skip-offline",
                        "cleanup-broken-group-path-select-all",
                        "cleanup-broken-group-path-clean",
                        "cleanup-broken-item-0",
                        "cleanup-broken-copy-0",
                        "cleanup-broken-open-registry-0",
                    ],
                    scale,
                );
                window.click("cleanup-section-runtimes", cx);
            });
            settle_cleanup_motion(cx);
            cx.update(|window, cx| {
                window.render_frame(cx);
                assert_cleanup_controls_visible(
                    window,
                    &[
                        "cleanup-runtimes-card",
                        "cleanup-scan-runtimes",
                        "cleanup-runtime-item-0",
                        "cleanup-locate-0",
                    ],
                    scale,
                );
            });
        }
    }
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });
}

#[gpui_kit::test]
fn cleanup_broken_refs_support_single_and_batch_cleanup_with_backup_choice(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        window.click("cleanup-section-broken", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("cleanup-broken-delete-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::BrokenRefCleanupConfirm { candidates, backup }) => {
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].id, "path:3");
            assert!(*backup);
        }
        _ => panic!("expected broken-reference confirmation"),
    });
    cx.update(|window, cx| {
        window.click("broken-ref-cleanup-cancel", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.modal.is_none()));
    cx.update(|window, cx| {
        assert!(
            view.read(cx).page_focus.is_focused(window),
            "cancelling a Cleanup dialog keeps focus on the page root"
        );
        window.click("cleanup-broken-delete-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::BrokenRefCleanupConfirm { candidates, .. }) => {
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].id, "path:3");
        }
        _ => panic!("expected broken-reference confirmation after retry"),
    });
    cx.update(|window, cx| {
        window.click("broken-ref-cleanup-backup", cx);
        window.render_frame(cx);
        window.click("broken-ref-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let report = view.sweep_report.as_ref().expect("report");
        assert_eq!(report.broken.len(), 1);
        assert_eq!(report.broken[0].id, "shell:contoso");
    });
    assert_eq!(
        actions.broken_ref_cleanups(),
        vec![(vec!["path:3".to_string()], false)]
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            view.read(cx).task_focus.is_focused(window),
            "broken-reference cleanup hands focus to the task outcome"
        );
    });
    cx.simulate_keystrokes("ctrl-7");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
    cx.simulate_keystrokes("ctrl-6");
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-select-all", cx);
        window.render_frame(cx);
        window.click("cleanup-broken-cleanup-selected", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::BrokenRefCleanupConfirm { candidates, backup }) => {
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].id, "shell:contoso");
            assert!(*backup);
        }
        _ => panic!("expected batch confirmation"),
    });
    cx.update(|window, cx| {
        window.click("broken-ref-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let report = view.sweep_report.as_ref().expect("report");
        assert!(report.broken.is_empty());
    });
    assert_eq!(
        actions.broken_ref_cleanups(),
        vec![
            (vec!["path:3".to_string()], false),
            (vec!["shell:contoso".to_string()], true),
        ]
    );
}

#[gpui_kit::test]
fn cleanup_broken_ref_scan_reports_progress_and_cancel_keeps_previous_report(
    cx: &mut TestAppContext,
) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        window.click("cleanup-section-broken", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    let id = view.read_with(cx, |view, _| {
        view.tasks
            .active()
            .expect("broken-reference scan task")
            .id()
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_some());
        assert!(window.try_find("broken-ref-progress").is_some());
        assert!(window.try_find("broken-ref-progress-stage").is_some());
        assert!(window.try_find("broken-ref-progress-bar").is_some());
        assert!(window.try_find("broken-ref-progress-cancel").is_some());
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(view.tasks.apply_progress(
                id,
                TaskStage::BrokenRefScan(BrokenRefScanProgress {
                    phase: BrokenRefScanPhase::FirewallRules,
                    phase_index: 3,
                    phase_count: 5,
                    entries_checked: 42,
                    candidates_found: 7,
                }),
            ));
            cx.notify();
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, _| {
        assert!(window.try_find("broken-ref-progress-checked").is_some());
        assert!(window.try_find("broken-ref-progress-found").is_some());
        assert!(window.try_find("broken-ref-progress-stage").is_some());
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().is_none());
        assert!(view.sweep_report.is_some());
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_none());
        assert!(window.try_find("cleanup-sweep-result").is_some());
    });

    // Cancelling a rescan keeps the previous report and offers a retry.
    cx.update(|window, cx| {
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
        window.click("broken-ref-progress-cancel", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("broken-ref-progress-cancelling").is_some());
        assert_eq!(
            window.find("broken-ref-progress-cancel").label(),
            Some("Cancelling…")
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().is_none());
        assert!(view.sweep_report.is_some());
        let outcome = view.tasks.outcome().expect("cancelled outcome");
        assert_eq!(outcome.title, "Scan cancelled");
    });
    cx.update(|window, cx| {
        assert!(window.try_find("task-outcome-retry").is_some());
        window.click("task-outcome-retry", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let scans = actions
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("scan_broken_refs:"))
        .count();
    assert_eq!(scans, 3, "initial scan, cancelled rescan, and retry");
}

#[gpui_kit::test]
fn cleanup_runtime_analysis_reports_determinate_progress_and_cancels(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        window.click("cleanup-section-runtimes", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-runtimes", cx);
        window.render_frame(cx);
    });
    let id = view.read_with(cx, |view, _| {
        view.tasks
            .active()
            .expect("shared-runtime analysis task")
            .id()
    });
    cx.update(|window, _| {
        assert!(window.try_find("task-dock").is_some());
        assert!(window.try_find("runtime-progress").is_some());
        assert!(window.try_find("runtime-progress-stage").is_some());
        assert!(window.try_find("runtime-progress-bar").is_some());
        assert!(window.try_find("runtime-progress-apps").is_some());
        assert!(window.try_find("runtime-progress-cancel").is_some());
        assert!(
            window.try_find("runtime-progress-current").is_none(),
            "the current app stays folded into details"
        );
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(view.tasks.apply_progress(
                id,
                TaskStage::RuntimeAnalysis(RuntimeAnalysisProgress {
                    completed: 2,
                    total: 4,
                    current_app: Some("Contoso Editor".to_string()),
                    files_scanned: 17,
                }),
            ));
            cx.notify();
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        assert!(window.try_find("runtime-progress-files").is_some());
        assert!(window.try_find("runtime-progress-current").is_none());
        window.click("task-details-toggle", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("runtime-progress-current").is_some());
    });
    cx.update(|window, cx| {
        window.click("runtime-progress-cancel", cx);
        window.render_frame(cx);
    });
    cx.update(|window, _| {
        assert!(window.try_find("runtime-progress-cancelling").is_some());
        assert_eq!(
            window.find("runtime-progress-cancel").label(),
            Some("Cancelling…")
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().is_none());
        assert!(view.runtime_advisories.is_none());
        let outcome = view.tasks.outcome().expect("cancelled outcome");
        assert_eq!(outcome.title, "Scan cancelled");
    });
    cx.update(|window, cx| {
        assert!(window.try_find("task-outcome-retry").is_some());
        window.click("task-outcome-retry", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.tasks.active().is_none());
        assert!(view.tasks.outcome().is_none());
        assert!(view.runtime_advisories.is_some());
    });
    let analyses = actions
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("analyze_shared_runtimes:"))
        .count();
    assert_eq!(analyses, 2, "cancelled analysis and retry");
}

#[gpui_kit::test]
fn cleanup_broken_ref_groups_collapse_and_pin_headers(cx: &mut TestAppContext) {
    let candidate = |id: &str, kind: BrokenRefKind, index: usize| BrokenRefCandidate {
        id: id.to_string(),
        kind,
        source_location: match kind {
            BrokenRefKind::UserPathEntry => r"HKCU\Environment\Path".to_string(),
            BrokenRefKind::FirewallRule => {
                format!(
                    r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\{{contoso-{index}}}"
                )
            }
            _ => format!(r"HKCU\Software\Classes\Contoso\shell\{index}\command"),
        },
        raw_value: format!(r"C:\Tools\Gone{index}.exe"),
        target_path: format!(r"C:\Tools\Gone{index}.exe"),
        volume: VolumeDisposition::FixedLocal,
        actionable: true,
        note: String::new(),
    };
    let mut broken = Vec::new();
    for index in 0..20 {
        broken.push(candidate(
            &format!("path:{index}"),
            BrokenRefKind::UserPathEntry,
            index,
        ));
    }
    for index in 0..20 {
        broken.push(candidate(
            &format!("firewall:{index}"),
            BrokenRefKind::FirewallRule,
            100 + index,
        ));
    }
    let report = BrokenRefSweepReport {
        scanned_count: 100,
        broken,
        skipped_offline_or_removable: Vec::new(),
    };
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| window.render_frame(cx));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Off;
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.sweep_report_options = Some((false, true));
        view.broken_ref_collapsed_groups.clear();
        view.rebuild_broken_ref_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        assert!(window.try_find("cleanup-broken-group-path").is_some());
        let frame = window.find("cleanup-broken-list-frame").bounds();
        let result = window.find("cleanup-broken-result").bounds();
        assert!(
            window.try_find("cleanup-broken-item-0").is_some(),
            "broken list frame: {frame:?}, result: {result:?}"
        );
        window.click("cleanup-broken-group-path", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-item-0").is_none());
        assert!(window.try_find("cleanup-broken-group-firewall").is_some());
        assert!(window.try_find("cleanup-broken-item-20").is_some());
        window.click("cleanup-broken-group-path", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-broken-item-0").is_some());
    });

    let scroll_to = |cx: &mut VisualTestContext, view: &Entity<InventoryView>, top: f32| {
        view.update(cx, |view, cx| {
            view.cleanup_broken_scroll
                .set_offset(point(px(0.), px(-top)));
            cx.notify();
        });
        cx.update(|window, cx| window.render_frame(cx));
    };
    scroll_to(cx, &view, 200.);
    let frame_top =
        cx.update(|window, _| window.find("cleanup-broken-list-frame").bounds().origin.y);
    cx.update(|window, _| {
        let pinned = window.find("cleanup-broken-group-pinned-path").bounds();
        assert!(
            (pinned.origin.y - frame_top).abs() <= px(1.),
            "the path group sticks to the list top: {pinned:?} vs {frame_top:?}"
        );
    });
    let firewall_top = view.read_with(cx, |view, _| {
        let row = view.cleanup_broken_list.header_rows[1];
        view.cleanup_broken_list.tops[row].as_f32()
    });
    scroll_to(cx, &view, firewall_top - 10.);
    cx.update(|window, _| {
        let pinned = window.find("cleanup-broken-group-pinned-path").bounds();
        assert!(
            pinned.origin.y < frame_top - px(20.),
            "the firewall group pushes the path header out: {pinned:?} vs {frame_top:?}"
        );
    });
    scroll_to(cx, &view, firewall_top);
    cx.update(|window, _| {
        assert!(
            window
                .try_find("cleanup-broken-group-pinned-path")
                .is_none()
        );
        assert!(window.try_find("cleanup-broken-group-firewall").is_some());
    });
    scroll_to(cx, &view, firewall_top + 1.);
    cx.update(|window, _| {
        assert!(
            window
                .try_find("cleanup-broken-group-pinned-firewall")
                .is_some()
        );
    });
}

#[gpui_kit::test]
fn cleanup_broken_ref_group_controls_select_and_clean_only_actionable_items(
    cx: &mut TestAppContext,
) {
    let candidate = |id: &str, kind: BrokenRefKind, actionable: bool| BrokenRefCandidate {
        id: id.to_string(),
        kind,
        source_location: match kind {
            BrokenRefKind::UserPathEntry => r"HKCU\Environment\Path".to_string(),
            _ => r"HKCU\Software\Classes\Contoso\shell\open\command".to_string(),
        },
        raw_value: format!(r"C:\Tools\{id}.exe"),
        target_path: format!(r"C:\Tools\{id}.exe"),
        volume: VolumeDisposition::FixedLocal,
        actionable,
        note: String::new(),
    };
    let report = BrokenRefSweepReport {
        scanned_count: 4,
        broken: vec![
            candidate("path:0", BrokenRefKind::UserPathEntry, true),
            candidate("path:1", BrokenRefKind::UserPathEntry, true),
            candidate("path:2", BrokenRefKind::UserPathEntry, false),
            candidate("shell:contoso", BrokenRefKind::ShellContextVerb, true),
        ],
        skipped_offline_or_removable: Vec::new(),
    };
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(720.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Off;
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.sweep_report_options = Some((false, true));
        view.broken_ref_collapsed_groups.clear();
        view.broken_ref_selection.clear();
        view.rebuild_broken_ref_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        let frame = window.find("cleanup-broken-list-frame").bounds();
        let frame_right = frame.origin.x + frame.size.width;
        for id in [
            "cleanup-broken-group-path-select-all",
            "cleanup-broken-group-path-clean",
            "cleanup-broken-delete-0",
        ] {
            let control = window.find(id).bounds();
            assert!(
                control.origin.x + control.size.width <= frame_right - px(16.),
                "{id} must stay clear of the overlay scrollbar: {control:?} vs {frame:?}"
            );
        }
        assert!(window.try_find("cleanup-broken-item-0").is_some());
        window.click("cleanup-broken-check-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_selection.contains("path:0"));
        assert!(!view.broken_ref_selection.contains("path:1"));
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-group-path-select-all", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("cleanup-broken-item-0").is_some(),
            "select-all must not collapse the group"
        );
    });
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_selection.contains("path:0"));
        assert!(view.broken_ref_selection.contains("path:1"));
        assert!(!view.broken_ref_selection.contains("path:2"));
        assert!(!view.broken_ref_selection.contains("shell:contoso"));
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-group-path-select-all", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(!view.broken_ref_selection.contains("path:0"));
        assert!(!view.broken_ref_selection.contains("path:1"));
        assert!(!view.broken_ref_selection.contains("path:2"));
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-group-path-clean", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("cleanup-broken-item-0").is_some(),
            "group cleanup must not collapse the group"
        );
    });
    view.read_with(cx, |view, _| match &view.modal {
        Some(Modal::BrokenRefCleanupConfirm { candidates, backup }) => {
            assert_eq!(
                candidates
                    .iter()
                    .map(|candidate| candidate.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["path:0", "path:1"]
            );
            assert!(*backup);
        }
        _ => panic!("expected broken-reference confirmation"),
    });
    cx.update(|window, cx| {
        window.click("broken-ref-cleanup-cancel", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.modal.is_none()));
}

#[gpui_kit::test]
fn cleanup_runtime_groups_collapse_and_pin_headers(cx: &mut TestAppContext) {
    let advisory = |index: usize, status: RuntimeAdvisoryStatus| RuntimeAdvisory {
        app_id: if index == 0 {
            "contoso".to_string()
        } else {
            format!("contoso-runtime-{index}")
        },
        runtime_name: format!("Contoso Runtime {index}"),
        family: RuntimeFamily::VcRedist2015To2022,
        status,
        referencing_apps: match status {
            RuntimeAdvisoryStatus::ReferencedByApps => vec!["Contoso Editor".to_string()],
            RuntimeAdvisoryStatus::NoStaticReferenceFound => Vec::new(),
        },
        shared_dll_ref_count: None,
        auto_selected: false,
        note: String::new(),
    };
    let mut advisories = Vec::new();
    for index in 0..20 {
        advisories.push(advisory(index, RuntimeAdvisoryStatus::ReferencedByApps));
    }
    for index in 20..30 {
        advisories.push(advisory(
            index,
            RuntimeAdvisoryStatus::NoStaticReferenceFound,
        ));
    }
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    cx.update(|window, cx| window.render_frame(cx));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::Runtimes;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Off;
        view.runtime_advisories = Some(std::rc::Rc::new(advisories));
        view.runtime_collapsed_groups.clear();
        view.rebuild_runtime_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        let frame = window.find("cleanup-runtimes-list-frame").bounds();
        let locate = window.find("cleanup-locate-0").bounds();
        assert!(
            locate.origin.x + locate.size.width <= frame.origin.x + frame.size.width - px(16.),
            "runtime row actions must stay clear of the overlay scrollbar: {locate:?} vs {frame:?}"
        );
        assert!(
            window
                .try_find("cleanup-runtimes-group-referenced")
                .is_some()
        );
        assert!(window.try_find("cleanup-runtime-item-0").is_some());
        window.click("cleanup-runtimes-group-referenced", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-runtime-item-0").is_none());
        assert!(
            window
                .try_find("cleanup-runtimes-group-unreferenced")
                .is_some()
        );
        assert!(window.try_find("cleanup-runtime-item-20").is_some());
        window.click("cleanup-runtimes-group-referenced", cx);
        window.render_frame(cx);
        assert!(window.try_find("cleanup-runtime-item-0").is_some());
    });

    let scroll_to = |cx: &mut VisualTestContext, view: &Entity<InventoryView>, top: f32| {
        view.update(cx, |view, cx| {
            view.cleanup_runtime_scroll
                .set_offset(point(px(0.), px(-top)));
            cx.notify();
        });
        cx.update(|window, cx| window.render_frame(cx));
    };
    scroll_to(cx, &view, 200.);
    let frame_top =
        cx.update(|window, _| window.find("cleanup-runtimes-list-frame").bounds().origin.y);
    cx.update(|window, _| {
        let pinned = window
            .find("cleanup-runtimes-group-pinned-referenced")
            .bounds();
        assert!(
            (pinned.origin.y - frame_top).abs() <= px(1.),
            "the referenced group sticks to the list top: {pinned:?} vs {frame_top:?}"
        );
    });
    let unreferenced_top = view.read_with(cx, |view, _| {
        let row = view.cleanup_runtime_list.header_rows[1];
        view.cleanup_runtime_list.tops[row].as_f32()
    });
    scroll_to(cx, &view, unreferenced_top - 10.);
    cx.update(|window, _| {
        let pinned = window
            .find("cleanup-runtimes-group-pinned-referenced")
            .bounds();
        assert!(
            pinned.origin.y < frame_top - px(20.),
            "the unreferenced group pushes the previous header out: {pinned:?} vs {frame_top:?}"
        );
    });
    scroll_to(cx, &view, unreferenced_top);
    cx.update(|window, _| {
        assert!(
            window
                .try_find("cleanup-runtimes-group-pinned-referenced")
                .is_none()
        );
        assert!(
            window
                .try_find("cleanup-runtimes-group-unreferenced")
                .is_some()
        );
    });
    scroll_to(cx, &view, unreferenced_top + 1.);
    cx.update(|window, _| {
        assert!(
            window
                .try_find("cleanup-runtimes-group-pinned-unreferenced")
                .is_some()
        );
    });
}

#[gpui_kit::test]
fn cleanup_broken_ref_groups_animate_collapse_and_expand(cx: &mut TestAppContext) {
    let candidate = |id: &str, kind: BrokenRefKind, index: usize| BrokenRefCandidate {
        id: id.to_string(),
        kind,
        source_location: match kind {
            BrokenRefKind::UserPathEntry => r"HKCU\Environment\Path".to_string(),
            BrokenRefKind::FirewallRule => format!(
                r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\{{contoso-{index}}}"
            ),
            _ => format!(r"HKCU\Software\Classes\Contoso\shell\{index}\command"),
        },
        raw_value: format!(r"C:\Tools\Gone{index}.exe"),
        target_path: format!(r"C:\Tools\Gone{index}.exe"),
        volume: VolumeDisposition::FixedLocal,
        actionable: true,
        note: String::new(),
    };
    let mut broken = Vec::new();
    for index in 0..3 {
        broken.push(candidate(
            &format!("path:{index}"),
            BrokenRefKind::UserPathEntry,
            index,
        ));
    }
    for index in 0..3 {
        broken.push(candidate(
            &format!("firewall:{index}"),
            BrokenRefKind::FirewallRule,
            100 + index,
        ));
    }
    let report = BrokenRefSweepReport {
        scanned_count: 10,
        broken,
        skipped_offline_or_removable: Vec::new(),
    };
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(800.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Full;
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.sweep_report_options = Some((false, true));
        view.broken_ref_collapsed_groups.clear();
        view.broken_ref_group_motion = None;
        view.rebuild_broken_ref_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    let firewall_y = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            window
                .find("cleanup-broken-group-firewall")
                .bounds()
                .origin
                .y
        })
    };
    let open_y = firewall_y(cx);

    cx.update(|window, cx| {
        window.click("cleanup-broken-group-path", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_group_motion.is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let collapsing_y = firewall_y(cx);
    assert!(
        collapsing_y < open_y,
        "the firewall group should move up during collapse: {open_y:?} -> {collapsing_y:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let collapsed_y = firewall_y(cx);
    assert!(
        collapsed_y <= collapsing_y,
        "collapse should settle at its compact position"
    );
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_group_motion.is_none());
        assert!(view.broken_ref_collapsed_groups.contains("path"));
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-group-path", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_group_motion.is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let expanding_y = firewall_y(cx);
    assert!(
        expanding_y > collapsed_y && expanding_y < open_y,
        "the firewall group should move down progressively during expand: {collapsed_y:?} -> {expanding_y:?} -> {open_y:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let reopened_y = firewall_y(cx);
    assert!((reopened_y - open_y).abs() <= px(1.));
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_group_motion.is_none());
        assert!(!view.broken_ref_collapsed_groups.contains("path"));
    });
}

#[gpui_kit::test]
fn cleanup_runtime_groups_animate_collapse_and_expand(cx: &mut TestAppContext) {
    let advisory = |index: usize, status: RuntimeAdvisoryStatus| RuntimeAdvisory {
        app_id: format!("contoso-runtime-{index}"),
        runtime_name: format!("Contoso Runtime {index}"),
        family: RuntimeFamily::VcRedist2015To2022,
        status,
        referencing_apps: match status {
            RuntimeAdvisoryStatus::ReferencedByApps => vec!["Contoso Editor".to_string()],
            RuntimeAdvisoryStatus::NoStaticReferenceFound => Vec::new(),
        },
        shared_dll_ref_count: None,
        auto_selected: false,
        note: String::new(),
    };
    let mut advisories = Vec::new();
    for index in 0..3 {
        advisories.push(advisory(index, RuntimeAdvisoryStatus::ReferencedByApps));
    }
    for index in 3..6 {
        advisories.push(advisory(
            index,
            RuntimeAdvisoryStatus::NoStaticReferenceFound,
        ));
    }
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(800.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::Runtimes;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Full;
        view.runtime_advisories = Some(std::rc::Rc::new(advisories));
        view.runtime_collapsed_groups.clear();
        view.runtime_group_motion = None;
        view.rebuild_runtime_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    let unreferenced_y = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            window
                .find("cleanup-runtimes-group-unreferenced")
                .bounds()
                .origin
                .y
        })
    };
    let open_y = unreferenced_y(cx);

    cx.update(|window, cx| {
        window.click("cleanup-runtimes-group-referenced", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.runtime_group_motion.is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let collapsing_y = unreferenced_y(cx);
    assert!(
        collapsing_y < open_y,
        "the unreferenced group should move up during collapse: {open_y:?} -> {collapsing_y:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let collapsed_y = unreferenced_y(cx);
    assert!(
        collapsed_y <= collapsing_y,
        "collapse should settle at its compact position"
    );
    view.read_with(cx, |view, _| {
        assert!(view.runtime_group_motion.is_none());
        assert!(view.runtime_collapsed_groups.contains("referenced"));
    });

    cx.update(|window, cx| {
        window.click("cleanup-runtimes-group-referenced", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.runtime_group_motion.is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let expanding_y = unreferenced_y(cx);
    assert!(
        expanding_y > collapsed_y && expanding_y < open_y,
        "the unreferenced group should move down progressively during expand: {collapsed_y:?} -> {expanding_y:?} -> {open_y:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let reopened_y = unreferenced_y(cx);
    assert!((reopened_y - open_y).abs() <= px(1.));
    view.read_with(cx, |view, _| {
        assert!(view.runtime_group_motion.is_none());
        assert!(!view.runtime_collapsed_groups.contains("referenced"));
    });
}

#[gpui_kit::test]
fn cleanup_broken_skipped_panel_animates_collapse_and_expand(cx: &mut TestAppContext) {
    let skipped = (0..2)
        .map(|index| BrokenRefCandidate {
            id: format!("skipped:{index}"),
            kind: BrokenRefKind::UserPathEntry,
            source_location: r"HKCU\Environment\Path".to_string(),
            raw_value: format!(r"Z:\Tools\Gone{index}.exe"),
            target_path: format!(r"Z:\Tools\Gone{index}.exe"),
            volume: VolumeDisposition::RemovableOrOffline,
            actionable: false,
            note: String::new(),
        })
        .collect::<Vec<_>>();
    let report = BrokenRefSweepReport {
        scanned_count: 10,
        broken: vec![BrokenRefCandidate {
            id: "path:0".to_string(),
            kind: BrokenRefKind::UserPathEntry,
            source_location: r"HKCU\Environment\Path".to_string(),
            raw_value: r"C:\Tools\Gone.exe".to_string(),
            target_path: r"C:\Tools\Gone.exe".to_string(),
            volume: VolumeDisposition::FixedLocal,
            actionable: true,
            note: String::new(),
        }],
        skipped_offline_or_removable: skipped,
    };
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(800.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Full;
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.sweep_report_options = Some((false, true));
        view.broken_ref_collapsed_groups.clear();
        view.broken_ref_group_motion = None;
        view.broken_ref_skipped_open = false;
        view.broken_ref_skipped_motion = None;
        view.cleanup_broken_skipped_row_sizes = capture_row_sizes(2, 96.);
        view.rebuild_broken_ref_list();
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    let panel_height = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            window
                .find("cleanup-broken-skipped-result")
                .bounds()
                .size
                .height
        })
    };
    let collapsed_height = panel_height(cx);
    assert!(collapsed_height < px(40.));

    cx.update(|window, cx| {
        window.click("cleanup-broken-skipped-toggle", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_skipped_motion.is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let expanding_height = panel_height(cx);
    assert!(
        expanding_height > collapsed_height && expanding_height < px(132.),
        "the skipped panel should grow progressively: {collapsed_height:?} -> {expanding_height:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let open_height = panel_height(cx);
    assert!((open_height - px(132.)).abs() <= px(1.));
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_skipped_motion.is_none());
        assert!(view.broken_ref_skipped_open);
    });

    cx.update(|window, cx| {
        window.click("cleanup-broken-skipped-toggle", cx);
        window.render_frame(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(80));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let collapsing_height = panel_height(cx);
    assert!(
        collapsing_height < open_height && collapsing_height > collapsed_height,
        "the skipped panel should shrink progressively: {open_height:?} -> {collapsing_height:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let closed_height = panel_height(cx);
    assert!((closed_height - collapsed_height).abs() <= px(1.));
    view.read_with(cx, |view, _| {
        assert!(view.broken_ref_skipped_motion.is_none());
        assert!(!view.broken_ref_skipped_open);
    });
}

#[gpui_kit::test]
fn cleanup_broken_refs_wheel_scroll_glides_and_settles(cx: &mut TestAppContext) {
    let candidate = |index: usize| BrokenRefCandidate {
        id: format!("path:{index}"),
        kind: BrokenRefKind::UserPathEntry,
        source_location: r"HKCU\Environment\Path".to_string(),
        raw_value: format!(r"C:\Tools\Gone{index}.exe"),
        target_path: format!(r"C:\Tools\Gone{index}.exe"),
        volume: VolumeDisposition::FixedLocal,
        actionable: true,
        note: String::new(),
    };
    let report = BrokenRefSweepReport {
        scanned_count: 20,
        broken: (0..20).map(candidate).collect(),
        skipped_offline_or_removable: Vec::new(),
    };
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::BrokenReferences;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Full;
        view.sweep_report = Some(std::rc::Rc::new(report));
        view.sweep_report_options = Some((false, true));
        view.broken_ref_collapsed_groups.clear();
        view.broken_ref_group_motion = None;
        view.rebuild_broken_ref_list();
        view.cleanup_broken_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    let position =
        cx.update(|window, _| window.find("cleanup-broken-list-frame").bounds().center());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    cx.update(|window, cx| window.render_frame(cx));

    cx.executor().advance_clock(Duration::from_millis(16));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let intermediate = view.read_with(cx, |view, _| view.cleanup_broken_scroll.offset().y);
    assert!(
        intermediate < px(-1.) && intermediate > px(-99.),
        "broken reference scrolling should move through intermediate offsets, got {intermediate:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(400));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let settled = view.read_with(cx, |view, _| view.cleanup_broken_scroll.offset().y);
    assert!(
        (settled - px(-100.)).abs() <= px(1.),
        "broken reference scrolling should settle at the requested target, got {settled:?}"
    );
}

#[gpui_kit::test]
fn cleanup_runtimes_wheel_scroll_glides_and_settles(cx: &mut TestAppContext) {
    let advisories = (0..20)
        .map(|index| RuntimeAdvisory {
            app_id: format!("contoso-runtime-{index}"),
            runtime_name: format!("Contoso Runtime {index}"),
            family: RuntimeFamily::VcRedist2015To2022,
            status: RuntimeAdvisoryStatus::ReferencedByApps,
            referencing_apps: vec!["Contoso Editor".to_string()],
            shared_dll_ref_count: None,
            auto_selected: false,
            note: String::new(),
        })
        .collect::<Vec<_>>();
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    let handle = cx.windows()[0];
    cx.simulate_window_resize(handle, size(px(900.), px(560.)));
    view.update(cx, |view, cx| {
        view.page = super::InventoryPage::Cleanup;
        view.cleanup_section = crate::cleanup_page::CleanupSection::Runtimes;
        view.cleanup_motion = None;
        view.resolved_appearance.motion = EffectiveMotion::Full;
        view.runtime_advisories = Some(std::rc::Rc::new(advisories));
        view.runtime_collapsed_groups.clear();
        view.runtime_group_motion = None;
        view.rebuild_runtime_list();
        view.cleanup_runtime_scroll
            .set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    cx.update(|window, cx| window.render_frame(cx));

    let position =
        cx.update(|window, _| window.find("cleanup-runtimes-list-frame").bounds().center());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    cx.update(|window, cx| window.render_frame(cx));

    cx.executor().advance_clock(Duration::from_millis(16));
    cx.update(|window, cx| {
        assert!(window.simulate_next_frame(cx) > 0);
        window.render_frame(cx);
    });
    let intermediate = view.read_with(cx, |view, _| view.cleanup_runtime_scroll.offset().y);
    assert!(
        intermediate < px(-1.) && intermediate > px(-99.),
        "runtime scrolling should move through intermediate offsets, got {intermediate:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(400));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    });
    let settled = view.read_with(cx, |view, _| view.cleanup_runtime_scroll.offset().y);
    assert!(
        (settled - px(-100.)).abs() <= px(1.),
        "runtime scrolling should settle at the requested target, got {settled:?}"
    );
}

#[gpui_kit::test]
fn cleanup_scan_task_dock_fits_at_supported_scales(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.tasks.start(
                "Scanning broken references".to_string(),
                TaskStage::BrokenRefScan(BrokenRefScanProgress {
                    phase: BrokenRefScanPhase::FirewallRules,
                    phase_index: 3,
                    phase_count: 5,
                    entries_checked: 42,
                    candidates_found: 7,
                }),
            );
            view.tasks.toggle_details();
            cx.notify();
        });
    });
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let dock = window.find("task-dock").bounds();
            let bar = window.find("broken-ref-progress-bar").bounds();
            let cancel = window.find("broken-ref-progress-cancel").bounds();
            assert!(dock.origin.x >= px(0.) && dock.origin.y >= px(0.));
            assert!(
                dock.origin.x + dock.size.width <= px(901.),
                "broken-reference task dock overflows horizontally at {scale}"
            );
            assert!(
                dock.origin.y + dock.size.height <= px(561.),
                "broken-reference task dock overflows vertically at {scale}"
            );
            assert!(bar.size.width > px(0.), "progress bar visible at {scale}");
            assert!(
                cancel.size.width > px(0.),
                "cancel button visible at {scale}"
            );
            assert!(cancel.origin.x + cancel.size.width <= px(901.));
        });
    }
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let id = view.tasks.active().expect("task").id();
            assert!(view.tasks.apply_progress(
                id,
                TaskStage::RuntimeAnalysis(RuntimeAnalysisProgress {
                    completed: 2,
                    total: 4,
                    current_app: Some("Contoso Editor".to_string()),
                    files_scanned: 17,
                }),
            ));
            cx.notify();
        });
    });
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let dock = window.find("task-dock").bounds();
            let bar = window.find("runtime-progress-bar").bounds();
            let cancel = window.find("runtime-progress-cancel").bounds();
            assert!(dock.origin.x >= px(0.) && dock.origin.y >= px(0.));
            assert!(
                dock.origin.x + dock.size.width <= px(901.),
                "runtime task dock overflows horizontally at {scale}"
            );
            assert!(
                dock.origin.y + dock.size.height <= px(561.),
                "runtime task dock overflows vertically at {scale}"
            );
            assert!(bar.size.width > px(0.), "progress bar visible at {scale}");
            assert!(
                cancel.size.width > px(0.),
                "cancel button visible at {scale}"
            );
            assert!(cancel.origin.x + cancel.size.width <= px(901.));
            assert!(window.try_find("runtime-progress-current").is_some());
        });
    }
}

#[gpui_kit::test]
fn broken_ref_cleanup_confirm_fits_at_supported_scales(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
        window.click("cleanup-section-broken", cx);
        window.render_frame(cx);
        window.click("cleanup-scan-broken", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("cleanup-broken-delete-0", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::BrokenRefCleanupConfirm { .. })
        ));
    });
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("modal-card").bounds();
            let body = window.find("broken-ref-cleanup-confirm-body").bounds();
            assert!(
                body.origin.x > card.origin.x,
                "confirm body has horizontal padding at {scale}"
            );
            assert!(
                body.origin.x + body.size.width < card.origin.x + card.size.width,
                "confirm body fits inside the card at {scale}"
            );
            assert!(
                body.origin.y > card.origin.y,
                "confirm body clears the header at {scale}"
            );
            for id in ["broken-ref-cleanup-cancel", "broken-ref-cleanup-confirm"] {
                let bounds = window.find(id).bounds();
                assert!(bounds.size.width > px(0.), "{id} visible at {scale}");
                assert!(
                    bounds.origin.x + bounds.size.width <= card.origin.x + card.size.width + px(1.),
                    "{id} stays inside the card at {scale}"
                );
                assert!(
                    bounds.origin.y + bounds.size.height
                        <= card.origin.y + card.size.height + px(1.),
                    "{id} stays inside the card vertically at {scale}"
                );
            }
        });
    }
    cx.update(|window, cx| {
        assert_eq!(
            window.find("broken-ref-cleanup-cancel").label(),
            Some("Cancel")
        );
        assert!(window.try_find("broken-ref-cleanup-backup-hint").is_some());
        window.click("broken-ref-cleanup-backup", cx);
        window.render_frame(cx);
        assert!(window.try_find("broken-ref-cleanup-backup-hint").is_some());
        assert_eq!(
            window.find("broken-ref-cleanup-confirm").label(),
            Some("Clean without backup")
        );
    });
}

#[gpui_kit::test]
fn mouse_back_and_forward_navigate_pages_settings_and_modals(cx: &mut TestAppContext) {
    let (view, cx) = open_view(cx, FakeSource::ok(fixture_apps()), Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("nav-cleanup", cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        window.click("nav-settings", cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        window.click("settings-cat-appearance", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert_eq!(view.settings_category, super::SettingsCategory::Appearance);
    });

    let back = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_mouse_down(
            point(px(400.), px(300.)),
            MouseButton::Navigate(NavigationDirection::Back),
            Modifiers::none(),
        );
        cx.update(|window, cx| window.render_frame(cx));
    };
    let forward = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_mouse_down(
            point(px(400.), px(300.)),
            MouseButton::Navigate(NavigationDirection::Forward),
            Modifiers::none(),
        );
        cx.update(|window, cx| window.render_frame(cx));
    };

    back(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert_eq!(view.settings_category, super::SettingsCategory::General);
    });
    back(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Cleanup);
    });
    forward(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert_eq!(view.settings_category, super::SettingsCategory::General);
    });
    forward(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert_eq!(view.settings_category, super::SettingsCategory::Appearance);
    });

    // A new navigation truncates forward history.
    back(cx);
    back(cx);
    forward(cx);
    cx.update(|window, cx| {
        window.click("nav-store-apps", cx);
        window.render_frame(cx);
    });
    forward(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::StoreApps);
    });
    back(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page, super::InventoryPage::Settings);
        assert_eq!(view.settings_category, super::SettingsCategory::General);
    });

    // Back closes an open modal without changing the page; Forward is ignored.
    cx.update(|window, cx| {
        window.click("settings-cat-about", cx);
        window.render_frame(cx);
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        loop {
            let current = view.read(cx).settings_scroll.offset().y;
            let bottom = view.read(cx).settings_scroll.max_offset().y;
            if current <= -bottom {
                break;
            }
            let next = (current - px(40.)).max(-bottom);
            view.update(cx, |view, cx| {
                view.settings_scroll.set_offset(point(px(0.), next));
                cx.notify();
            });
            window.render_frame(cx);
        }
        window.click("settings-self-uninstall", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::SelfUninstallConfirm { .. })
        ));
    });
    let modal_back = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_mouse_down(
            point(px(20.), px(150.)),
            MouseButton::Navigate(NavigationDirection::Back),
            Modifiers::none(),
        );
        cx.update(|window, cx| window.render_frame(cx));
    };
    let modal_forward = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_mouse_down(
            point(px(20.), px(150.)),
            MouseButton::Navigate(NavigationDirection::Forward),
            Modifiers::none(),
        );
        cx.update(|window, cx| window.render_frame(cx));
    };
    modal_back(cx);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
    modal_forward(cx);
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        assert_eq!(view.page, super::InventoryPage::Settings);
    });
}

fn fake_slim_plan(include_config: bool) -> SlimmingPlan {
    SlimmingPlan {
        app_id: "contoso".to_string(),
        app_name: "Contoso Editor".to_string(),
        include_config,
        backup_by_default: true,
        items: vec![
            SlimmingCandidate {
                path: r"C:\Users\Contoso\AppData\Local\Contoso\Cache".to_string(),
                category: SemanticCategory::CacheOrTemp,
                size_bytes: 2048,
                selected: true,
                blocked_reason: None,
            },
            SlimmingCandidate {
                path: r"C:\Users\Contoso\AppData\Local\Contoso\logs".to_string(),
                category: SemanticCategory::LogsOrDumps,
                size_bytes: 512,
                selected: true,
                blocked_reason: None,
            },
            SlimmingCandidate {
                path: r"C:\Users\Contoso\AppData\Roaming\Contoso\config".to_string(),
                category: SemanticCategory::Config,
                size_bytes: 256,
                selected: include_config,
                blocked_reason: None,
            },
            SlimmingCandidate {
                path: r"C:\Users\Contoso\AppData\Roaming\Contoso\saves".to_string(),
                category: SemanticCategory::UserDataOrSaves,
                size_bytes: 4096,
                selected: false,
                blocked_reason: Some(
                    "Suspected user data or saves are never selected.".to_string(),
                ),
            },
        ],
        protected_user_data_skipped: 1,
    }
}

#[gpui_kit::test]
fn cache_slimming_confirms_and_cleans_verified_cache_targets(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_slim_plan(fake_slim_plan(false));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::ok(fixture_apps()),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::SlimConfirm {
                mode: CleanupMode::Backup,
                ..
            })
        ));
    });
    cx.update(|window, cx| {
        assert!(view.read(cx).modal_focus.is_focused(window));
        assert!(window.try_find("slim-cleanup-confirm").is_some());
        assert!(window.try_find("slim-cleanup-cancel").is_some());
        assert!(window.try_find("slim-cleanup-backup").is_some());
        assert!(window.try_find("modal-ok").is_none());
    });
    assert!(!actions.calls().contains(&"clean".to_string()));

    cx.update(|window, cx| {
        window.click("slim-cleanup-cancel", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| assert!(view.modal.is_none()));
    cx.update(|window, cx| {
        assert!(
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            "cancelling the cache dialog returns focus to the search field"
        );
    });
    assert!(!actions.calls().contains(&"clean".to_string()));

    cx.update(|window, cx| {
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("slim-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cache cleanup outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Cache cleaned");
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        assert!(
            outcome
                .body
                .contains("Quarantine backup 1700000000-contoso"),
            "{}",
            outcome.body
        );
    });
    let cleaned = actions.cleaned_targets();
    assert_eq!(cleaned.len(), 1);
    let labels: Vec<String> = cleaned[0]
        .iter()
        .map(crate::leftover::target_label)
        .collect();
    assert_eq!(
        labels,
        vec![
            r"C:\Users\Contoso\AppData\Local\Contoso\Cache".to_string(),
            r"C:\Users\Contoso\AppData\Local\Contoso\logs".to_string(),
        ]
    );
    assert!(actions.calls().iter().any(|call| call == "clean"));
}

#[gpui_kit::test]
fn cache_slimming_honors_permanent_mode_and_reports_failures(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_slim_plan(fake_slim_plan(true));
    actions.set_clean_outcome(Ok(CleanupOutcome::Deleted {
        deleted_targets: 3,
        skipped_targets: 1,
        blocked_targets: Vec::new(),
    }));
    let (view, cx) = open_view_with_actions(
        cx,
        FakeSource::sequence([Ok(fixture_apps()), Ok(fixture_apps()), Ok(fixture_apps())]),
        actions.clone(),
        Locale::En,
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));

    cx.update(|window, cx| {
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("slim-cleanup-backup", cx);
        window.render_frame(cx);
    });
    view.read_with(cx, |view, _| {
        assert!(matches!(
            view.modal,
            Some(Modal::SlimConfirm {
                mode: CleanupMode::Permanent,
                ..
            })
        ));
    });
    cx.update(|window, cx| {
        window.click("slim-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view
            .tasks
            .outcome()
            .expect("permanent cache cleanup outcome");
        assert_eq!(outcome.tone, NoticeTone::Success);
        assert_eq!(outcome.title, "Cache deleted");
        assert!(
            outcome.body.contains("Items deleted: 3"),
            "{}",
            outcome.body
        );
        assert!(
            outcome.body.contains("No longer present before cleanup: 1"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
    let cleaned = actions.cleaned_targets();
    assert_eq!(cleaned.len(), 1);
    assert_eq!(
        cleaned[0].len(),
        3,
        "cache, log, and opted-in config targets are cleaned"
    );
    assert!(actions.calls().iter().any(|call| call == "clean_permanent"));
    assert!(!actions.calls().iter().any(|call| call == "clean"));

    actions.set_clean_outcome(Err("cache folder is in use".to_string()));
    cx.update(|window, cx| {
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("slim-cleanup-confirm", cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    view.read_with(cx, |view, _| {
        assert!(view.modal.is_none());
        let outcome = view.tasks.outcome().expect("cache cleanup failure outcome");
        assert_eq!(outcome.tone, NoticeTone::Error);
        assert_eq!(outcome.title, "Could not clean cache");
        assert!(
            outcome.body.contains("cache folder is in use"),
            "{}",
            outcome.body
        );
        assert!(outcome.action.is_none());
    });
}

#[gpui_kit::test]
fn cache_slimming_confirm_fits_at_supported_scales(cx: &mut TestAppContext) {
    let actions = Arc::new(FakeActions::new());
    actions.set_slim_plan(fake_slim_plan(false));
    let (view, cx) =
        open_view_with_actions(cx, FakeSource::ok(fixture_apps()), actions, Locale::En);
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.update(|window, cx| {
        window.click("details-slim-cache", cx);
        window.render_frame(cx);
    });
    cx.run_until_parked();
    let handle = cx.windows()[0];
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        cx.simulate_window_scale_factor_change(handle, scale);
        cx.simulate_window_resize(handle, size(px(900.), px(560.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            let card = window.find("modal-card").bounds();
            let confirm = window.find("slim-cleanup-confirm").bounds();
            let cancel = window.find("slim-cleanup-cancel").bounds();
            assert!(
                card.origin.x >= px(0.) && card.origin.y >= px(0.),
                "card outside the window at {scale}"
            );
            assert!(
                card.origin.x + card.size.width <= px(901.),
                "modal overflows horizontally at {scale}"
            );
            assert!(
                card.origin.y + card.size.height <= px(561.),
                "modal overflows vertically at {scale}"
            );
            assert!(confirm.size.width > px(0.), "confirm visible at {scale}");
            assert!(
                confirm.origin.x + confirm.size.width <= px(901.),
                "confirm overflows horizontally at {scale}"
            );
            assert!(
                confirm.origin.y + confirm.size.height <= px(561.),
                "confirm below the viewport at {scale}"
            );
            assert!(cancel.size.width > px(0.), "cancel visible at {scale}");
        });
    }
    view.read_with(cx, |view, _| {
        assert!(matches!(view.modal, Some(Modal::SlimConfirm { .. })));
    });
}
