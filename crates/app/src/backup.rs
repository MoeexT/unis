//! Application use cases for quarantine backups and restores.

use std::path::PathBuf;

use unis_core::{
    BackupManifest, BackupSummary, ELEVATION_PROTOCOL_VERSION, ElevatedCleanupMode,
    ElevatedCleanupRequest, ElevatedCleanupResponse, LeftoverTarget, NormalizedPath,
    OccupancyReport, OccupancyState, OccupancyUnknownReason, RegistryHive, SystemLocations,
    TargetOccupancy, normalize_backup_targets,
};
use unis_platform::{
    BackupObserver, BackupPhase, BackupProgress, BackupRequest, BackupRunOutcome, BackupStore,
    CleanupElevationBroker, DirectDeleteObserver, DirectDeleteOutcome, DirectDeleteProgress,
    DirectDeleteStore, OccupancyChecker, PlatformError, RestorePlan, RestoreReport,
    WindowsBackupStore, WindowsCleanupElevationBroker, WindowsOccupancyChecker,
    current_system_locations, is_current_process_elevated,
};

use crate::AppError;
use crate::leftover::LeftoverPreviewSession;
use crate::occupancy::check_occupancy_with;

/// Stage reported while selected leftovers are being cleaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupPhase {
    CheckingOccupancy,
    Capturing,
    Finalizing,
    Deleting,
}

/// Whether cleanup preserves selected leftovers in quarantine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupMode {
    Backup,
    Permanent,
}

/// Progress reported while selected leftovers are being cleaned off the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupProgress {
    pub phase: CleanupPhase,
    pub completed_targets: usize,
    pub total_targets: usize,
}

/// Details about a cancelled cleanup after rollback was attempted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupCancellation {
    pub phase: CleanupPhase,
    pub completed_targets: usize,
    pub total_targets: usize,
    pub rolled_back: bool,
    pub mode: CleanupMode,
}

/// Outcome of a cancellable cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOutcome {
    Completed {
        manifest: BackupManifest,
        skipped_targets: usize,
        blocked_targets: Vec<TargetOccupancy>,
    },
    Deleted {
        deleted_targets: usize,
        skipped_targets: usize,
        blocked_targets: Vec<TargetOccupancy>,
    },
    NothingToDo,
    Blocked {
        blocked_targets: Vec<TargetOccupancy>,
    },
    Cancelled(CleanupCancellation),
}

impl CleanupOutcome {
    pub fn blocked_targets(&self) -> &[TargetOccupancy] {
        match self {
            Self::Completed {
                blocked_targets, ..
            }
            | Self::Deleted {
                blocked_targets, ..
            }
            | Self::Blocked { blocked_targets } => blocked_targets,
            Self::NothingToDo | Self::Cancelled(_) => &[],
        }
    }
}

/// Split selected targets into cleanable and occupancy-blocked groups.
///
/// Registry targets are `NotApplicable` and stay cleanable. Targets whose
/// occupancy could not be established are blocked rather than assumed free.
fn partition_by_occupancy(
    targets: &[LeftoverTarget],
    occupancy: &OccupancyReport,
) -> (Vec<LeftoverTarget>, Vec<TargetOccupancy>) {
    let mut by_key: std::collections::BTreeMap<String, TargetOccupancy> = occupancy
        .items
        .iter()
        .cloned()
        .map(|item| (item.target.sort_key(), item))
        .collect();
    let mut cleanable = Vec::new();
    let mut blocked = Vec::new();
    for target in targets {
        match by_key.remove(&target.sort_key()) {
            Some(item) if item.blocks_cleanup() => blocked.push(item),
            Some(_) => cleanable.push(target.clone()),
            None => blocked.push(TargetOccupancy {
                target: target.clone(),
                state: OccupancyState::Unknown {
                    reason: OccupancyUnknownReason::NotChecked,
                },
            }),
        }
    }
    (cleanable, blocked)
}

/// Observer polled and notified while a cleanup runs off the UI thread.
pub trait CleanupObserver {
    fn progress(&mut self, _progress: CleanupProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by non-cancellable cleanup callers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopCleanupObserver;

impl CleanupObserver for NoopCleanupObserver {}

/// Back up the currently selected leftovers using the standard locations.
pub fn backup_selected_leftovers(
    session: &LeftoverPreviewSession,
) -> Result<CleanupOutcome, AppError> {
    backup_selected_leftovers_observed(session, &mut NoopCleanupObserver)
}

/// Back up the selected leftovers after checking occupancy with injected ports.
pub fn backup_selected_leftovers_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl BackupStore + ?Sized),
) -> Result<CleanupOutcome, AppError> {
    backup_selected_leftovers_observed_with(session, checker, store, &mut NoopCleanupObserver)
}

/// Back up the currently selected leftovers using the standard locations, reporting
/// progress and honouring cancellation.
pub fn backup_selected_leftovers_observed(
    session: &LeftoverPreviewSession,
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let store = WindowsBackupStore::default_location()?;
    let backup_root = store.root().to_path_buf();
    let locations = current_system_locations();
    backup_selected_leftovers_observed_with_elevation(
        session,
        &WindowsOccupancyChecker::new(),
        &store,
        &WindowsCleanupElevationBroker,
        is_current_process_elevated(),
        backup_root,
        &locations,
        observer,
    )
}

/// Whether any target lives under a machine-scope path or HKLM registry key
/// that typically requires administrator privileges to modify.
pub fn targets_require_elevation(targets: &[LeftoverTarget], locations: &SystemLocations) -> bool {
    targets
        .iter()
        .any(|target| target_requires_elevation(target, locations))
}

fn target_requires_elevation(target: &LeftoverTarget, locations: &SystemLocations) -> bool {
    match target {
        LeftoverTarget::RegistryKey(key) | LeftoverTarget::RegistryValue { key, .. } => {
            key.hive == RegistryHive::LocalMachine
        }
        LeftoverTarget::FileSystem(path) => {
            let Ok(normalized) = NormalizedPath::parse(path) else {
                return false;
            };
            [
                locations.program_files.as_deref(),
                locations.program_files_x86.as_deref(),
                locations.program_data.as_deref(),
                locations.windows_dir.as_deref(),
                locations.common_start_menu.as_deref(),
                locations.public_desktop.as_deref(),
            ]
            .into_iter()
            .flatten()
            .filter_map(|root| NormalizedPath::parse(root).ok())
            .any(|root| root.is_same_or_ancestor_of(&normalized))
        }
    }
}

fn is_access_denied_error(error: &PlatformError) -> bool {
    matches!(
        error,
        PlatformError::AccessDenied | PlatformError::BackupRegistry { code: 5 }
    )
}

#[allow(clippy::too_many_arguments)]
pub fn backup_selected_leftovers_observed_with_elevation(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl BackupStore + ?Sized),
    elevation: &(impl CleanupElevationBroker + ?Sized),
    already_elevated: bool,
    backup_root: PathBuf,
    locations: &SystemLocations,
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let targets = normalize_backup_targets(&session.selected_targets());
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let selected_targets = targets.len();
    let cancelled_before_capture = || CleanupCancellation {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
        rolled_back: true,
        mode: CleanupMode::Backup,
    };
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled_before_capture()));
    }
    observer.progress(CleanupProgress {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
    });
    let occupancy = check_occupancy_with(&targets, checker);
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled_before_capture()));
    }
    let (targets, blocked_targets) = partition_by_occupancy(&targets, &occupancy);
    if targets.is_empty() {
        return Ok(CleanupOutcome::Blocked { blocked_targets });
    }
    let total_targets = targets.len();

    let preview = session.preview();
    let run_elevated = |targets: Vec<LeftoverTarget>,
                        observer: &mut dyn CleanupObserver|
     -> Result<CleanupOutcome, AppError> {
        observer.progress(CleanupProgress {
            phase: CleanupPhase::Capturing,
            completed_targets: 0,
            total_targets,
        });
        let request = ElevatedCleanupRequest {
            version: ELEVATION_PROTOCOL_VERSION,
            mode: ElevatedCleanupMode::Backup,
            app_id: Some(preview.app_id.clone()),
            app_name: Some(preview.app_name.clone()),
            backup_root: backup_root.clone(),
            targets,
        };
        match elevation.run_cleanup(&request) {
            Ok(ElevatedCleanupResponse::BackupCompleted {
                manifest,
                skipped_targets,
            }) => Ok(CleanupOutcome::Completed {
                manifest,
                skipped_targets,
                blocked_targets: blocked_targets.clone(),
            }),
            Ok(ElevatedCleanupResponse::NothingToDo) => Ok(if blocked_targets.is_empty() {
                CleanupOutcome::NothingToDo
            } else {
                CleanupOutcome::Blocked {
                    blocked_targets: blocked_targets.clone(),
                }
            }),
            Ok(ElevatedCleanupResponse::Failed {
                deleted_targets,
                skipped_targets,
                message,
            }) => Err(AppError::ElevatedCleanupFailed {
                deleted_targets,
                skipped_targets,
                message,
            }),
            Ok(ElevatedCleanupResponse::PermanentDeleted { .. }) => {
                Err(AppError::UnexpectedElevatedOutcome)
            }
            Err(PlatformError::ElevationCancelled) => {
                Ok(CleanupOutcome::Cancelled(CleanupCancellation {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 0,
                    total_targets,
                    rolled_back: true,
                    mode: CleanupMode::Backup,
                }))
            }
            Err(error) => Err(error.into()),
        }
    };

    if !already_elevated && targets_require_elevation(&targets, locations) {
        return run_elevated(targets, observer);
    }

    let request = BackupRequest {
        app_id: Some(preview.app_id.clone()),
        app_name: Some(preview.app_name.clone()),
        targets: targets.clone(),
    };
    let mut platform_observer = PlatformCleanupObserver { observer };
    match store.backup_with_observer(&request, &mut platform_observer) {
        Ok(BackupRunOutcome::Completed {
            manifest,
            skipped_targets,
        }) => Ok(CleanupOutcome::Completed {
            manifest,
            skipped_targets,
            blocked_targets: blocked_targets.clone(),
        }),
        Ok(BackupRunOutcome::NothingToDo) => Ok(if blocked_targets.is_empty() {
            CleanupOutcome::NothingToDo
        } else {
            CleanupOutcome::Blocked {
                blocked_targets: blocked_targets.clone(),
            }
        }),
        Ok(BackupRunOutcome::Cancelled(cancellation)) => {
            Ok(CleanupOutcome::Cancelled(CleanupCancellation {
                phase: cleanup_phase(cancellation.phase),
                completed_targets: cancellation.completed_targets,
                total_targets: cancellation.total_targets,
                rolled_back: cancellation.rolled_back,
                mode: CleanupMode::Backup,
            }))
        }
        Err(error) if !already_elevated && is_access_denied_error(&error) => {
            run_elevated(targets, observer)
        }
        Err(error) => Err(error.into()),
    }
}

/// Back up the selected leftovers with injected ports, reporting progress and
/// honouring cancellation.
///
/// Cancellation is only honoured before a backup is published. If cancellation is
/// requested while the backup is already being published, the completed backup is
/// returned instead of pretending it was rolled back.
pub fn backup_selected_leftovers_observed_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl BackupStore + ?Sized),
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let targets = normalize_backup_targets(&session.selected_targets());
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let selected_targets = targets.len();
    let cancelled_before_capture = || CleanupCancellation {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
        rolled_back: true,
        mode: CleanupMode::Backup,
    };
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled_before_capture()));
    }
    observer.progress(CleanupProgress {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
    });
    let occupancy = check_occupancy_with(&targets, checker);
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled_before_capture()));
    }
    let (targets, blocked_targets) = partition_by_occupancy(&targets, &occupancy);
    if targets.is_empty() {
        return Ok(CleanupOutcome::Blocked { blocked_targets });
    }
    let preview = session.preview();
    let request = BackupRequest {
        app_id: Some(preview.app_id.clone()),
        app_name: Some(preview.app_name.clone()),
        targets,
    };
    let mut platform_observer = PlatformCleanupObserver { observer };
    match store.backup_with_observer(&request, &mut platform_observer)? {
        BackupRunOutcome::Completed {
            manifest,
            skipped_targets,
        } => Ok(CleanupOutcome::Completed {
            manifest,
            skipped_targets,
            blocked_targets: blocked_targets.clone(),
        }),
        BackupRunOutcome::NothingToDo => Ok(if blocked_targets.is_empty() {
            CleanupOutcome::NothingToDo
        } else {
            CleanupOutcome::Blocked { blocked_targets }
        }),
        BackupRunOutcome::Cancelled(cancellation) => {
            Ok(CleanupOutcome::Cancelled(CleanupCancellation {
                phase: cleanup_phase(cancellation.phase),
                completed_targets: cancellation.completed_targets,
                total_targets: cancellation.total_targets,
                rolled_back: cancellation.rolled_back,
                mode: CleanupMode::Backup,
            }))
        }
    }
}

fn cleanup_phase(phase: BackupPhase) -> CleanupPhase {
    match phase {
        BackupPhase::Capturing => CleanupPhase::Capturing,
        BackupPhase::Finalizing => CleanupPhase::Finalizing,
    }
}

struct PlatformCleanupObserver<'a> {
    observer: &'a mut dyn CleanupObserver,
}

impl BackupObserver for PlatformCleanupObserver<'_> {
    fn progress(&mut self, progress: BackupProgress) {
        self.observer.progress(CleanupProgress {
            phase: cleanup_phase(progress.phase),
            completed_targets: progress.completed_targets,
            total_targets: progress.total_targets,
        });
    }

    fn should_cancel(&self) -> bool {
        self.observer.should_cancel()
    }
}

/// Permanently delete the currently selected leftovers using the standard locations.
pub fn delete_selected_leftovers(
    session: &LeftoverPreviewSession,
) -> Result<CleanupOutcome, AppError> {
    delete_selected_leftovers_observed(session, &mut NoopCleanupObserver)
}

/// Permanently delete selected leftovers after checking occupancy with injected ports.
pub fn delete_selected_leftovers_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl DirectDeleteStore + ?Sized),
) -> Result<CleanupOutcome, AppError> {
    delete_selected_leftovers_observed_with(session, checker, store, &mut NoopCleanupObserver)
}

/// Permanently delete the selected leftovers using the standard locations, reporting
/// progress and honouring cancellation between targets.
pub fn delete_selected_leftovers_observed(
    session: &LeftoverPreviewSession,
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let store = WindowsBackupStore::default_location()?;
    let backup_root = store.root().to_path_buf();
    let locations = current_system_locations();
    delete_selected_leftovers_observed_with_elevation(
        session,
        &WindowsOccupancyChecker::new(),
        &store,
        &WindowsCleanupElevationBroker,
        is_current_process_elevated(),
        backup_root,
        &locations,
        observer,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn delete_selected_leftovers_observed_with_elevation(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl DirectDeleteStore + ?Sized),
    elevation: &(impl CleanupElevationBroker + ?Sized),
    already_elevated: bool,
    backup_root: PathBuf,
    locations: &SystemLocations,
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let targets = normalize_backup_targets(&session.selected_targets());
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let selected_targets = targets.len();
    let cancelled =
        |total_targets: usize, phase: CleanupPhase, completed_targets: usize| CleanupCancellation {
            phase,
            completed_targets,
            total_targets,
            rolled_back: completed_targets == 0,
            mode: CleanupMode::Permanent,
        };
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled(
            selected_targets,
            CleanupPhase::CheckingOccupancy,
            0,
        )));
    }
    observer.progress(CleanupProgress {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
    });
    let occupancy = check_occupancy_with(&targets, checker);
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled(
            selected_targets,
            CleanupPhase::CheckingOccupancy,
            0,
        )));
    }
    let (targets, blocked_targets) = partition_by_occupancy(&targets, &occupancy);
    if targets.is_empty() {
        return Ok(CleanupOutcome::Blocked { blocked_targets });
    }
    let total_targets = targets.len();

    let preview = session.preview();
    let run_elevated = |targets: Vec<LeftoverTarget>,
                        observer: &mut dyn CleanupObserver|
     -> Result<CleanupOutcome, AppError> {
        observer.progress(CleanupProgress {
            phase: CleanupPhase::Deleting,
            completed_targets: 0,
            total_targets,
        });
        let request = ElevatedCleanupRequest {
            version: ELEVATION_PROTOCOL_VERSION,
            mode: ElevatedCleanupMode::Permanent,
            app_id: Some(preview.app_id.clone()),
            app_name: Some(preview.app_name.clone()),
            backup_root: backup_root.clone(),
            targets,
        };
        match elevation.run_cleanup(&request) {
            Ok(ElevatedCleanupResponse::PermanentDeleted {
                deleted_targets,
                skipped_targets,
            }) => Ok(CleanupOutcome::Deleted {
                deleted_targets,
                skipped_targets,
                blocked_targets: blocked_targets.clone(),
            }),
            Ok(ElevatedCleanupResponse::NothingToDo) => Ok(if blocked_targets.is_empty() {
                CleanupOutcome::NothingToDo
            } else {
                CleanupOutcome::Blocked {
                    blocked_targets: blocked_targets.clone(),
                }
            }),
            Ok(ElevatedCleanupResponse::Failed {
                deleted_targets,
                skipped_targets,
                message,
            }) => Err(AppError::ElevatedCleanupFailed {
                deleted_targets,
                skipped_targets,
                message,
            }),
            Ok(ElevatedCleanupResponse::BackupCompleted { .. }) => {
                Err(AppError::UnexpectedElevatedOutcome)
            }
            Err(PlatformError::ElevationCancelled) => Ok(CleanupOutcome::Cancelled(cancelled(
                total_targets,
                CleanupPhase::Deleting,
                0,
            ))),
            Err(error) => Err(error.into()),
        }
    };

    if !already_elevated && targets_require_elevation(&targets, locations) {
        return run_elevated(targets, observer);
    }

    let mut platform_observer = DirectDeletePlatformObserver { observer };
    match store.delete_targets_with_observer(&targets, &mut platform_observer) {
        Ok(DirectDeleteOutcome::Completed {
            deleted_targets,
            skipped_targets,
        }) => Ok(CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
            blocked_targets: blocked_targets.clone(),
        }),
        Ok(DirectDeleteOutcome::NothingToDo) => Ok(if blocked_targets.is_empty() {
            CleanupOutcome::NothingToDo
        } else {
            CleanupOutcome::Blocked {
                blocked_targets: blocked_targets.clone(),
            }
        }),
        Ok(DirectDeleteOutcome::Cancelled {
            completed_targets, ..
        }) => Ok(CleanupOutcome::Cancelled(cancelled(
            total_targets,
            CleanupPhase::Deleting,
            completed_targets,
        ))),
        Ok(DirectDeleteOutcome::Failed {
            deleted_targets,
            skipped_targets,
            error,
        }) if deleted_targets == 0 && !already_elevated && is_access_denied_error(&error) => {
            let _ = skipped_targets;
            run_elevated(targets, observer)
        }
        Ok(DirectDeleteOutcome::Failed {
            deleted_targets,
            skipped_targets,
            error,
        }) => Err(AppError::PermanentDeleteFailed {
            deleted_targets,
            skipped_targets,
            source: *error,
        }),
        Err(error) if !already_elevated && is_access_denied_error(&error) => {
            run_elevated(targets, observer)
        }
        Err(error) => Err(error.into()),
    }
}

/// Permanently delete selected leftovers with injected ports.
///
/// Deletion is irreversible: cancellation only stops before the next target.
/// Targets already deleted are never reported as rolled back.
pub fn delete_selected_leftovers_observed_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl DirectDeleteStore + ?Sized),
    observer: &mut dyn CleanupObserver,
) -> Result<CleanupOutcome, AppError> {
    let targets = normalize_backup_targets(&session.selected_targets());
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let selected_targets = targets.len();
    let cancelled =
        |total_targets: usize, phase: CleanupPhase, completed_targets: usize| CleanupCancellation {
            phase,
            completed_targets,
            total_targets,
            rolled_back: completed_targets == 0,
            mode: CleanupMode::Permanent,
        };
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled(
            selected_targets,
            CleanupPhase::CheckingOccupancy,
            0,
        )));
    }
    observer.progress(CleanupProgress {
        phase: CleanupPhase::CheckingOccupancy,
        completed_targets: 0,
        total_targets: selected_targets,
    });
    let occupancy = check_occupancy_with(&targets, checker);
    if observer.should_cancel() {
        return Ok(CleanupOutcome::Cancelled(cancelled(
            selected_targets,
            CleanupPhase::CheckingOccupancy,
            0,
        )));
    }
    let (targets, blocked_targets) = partition_by_occupancy(&targets, &occupancy);
    if targets.is_empty() {
        return Ok(CleanupOutcome::Blocked { blocked_targets });
    }
    let total_targets = targets.len();
    let mut platform_observer = DirectDeletePlatformObserver { observer };
    match store.delete_targets_with_observer(&targets, &mut platform_observer)? {
        DirectDeleteOutcome::Completed {
            deleted_targets,
            skipped_targets,
        } => Ok(CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
            blocked_targets: blocked_targets.clone(),
        }),
        DirectDeleteOutcome::NothingToDo => Ok(if blocked_targets.is_empty() {
            CleanupOutcome::NothingToDo
        } else {
            CleanupOutcome::Blocked { blocked_targets }
        }),
        DirectDeleteOutcome::Cancelled {
            completed_targets, ..
        } => Ok(CleanupOutcome::Cancelled(cancelled(
            total_targets,
            CleanupPhase::Deleting,
            completed_targets,
        ))),
        DirectDeleteOutcome::Failed {
            deleted_targets,
            skipped_targets,
            error,
        } => Err(AppError::PermanentDeleteFailed {
            deleted_targets,
            skipped_targets,
            source: *error,
        }),
    }
}

struct DirectDeletePlatformObserver<'a> {
    observer: &'a mut dyn CleanupObserver,
}

impl DirectDeleteObserver for DirectDeletePlatformObserver<'_> {
    fn progress(&mut self, progress: DirectDeleteProgress) {
        self.observer.progress(CleanupProgress {
            phase: CleanupPhase::Deleting,
            completed_targets: progress.completed_targets,
            total_targets: progress.total_targets,
        });
    }

    fn should_cancel(&self) -> bool {
        self.observer.should_cancel()
    }
}

/// List every valid published backup in the standard quarantine.
pub fn list_backups() -> Result<Vec<BackupSummary>, AppError> {
    let store = WindowsBackupStore::default_location()?;
    list_backups_with(&store)
}

/// List backups using an injected store.
pub fn list_backups_with(
    store: &(impl BackupStore + ?Sized),
) -> Result<Vec<BackupSummary>, AppError> {
    Ok(store.list_backups()?)
}

/// Validate a backup and collect target conflicts using the standard store.
pub fn prepare_restore(backup_id: &str) -> Result<RestorePlan, AppError> {
    let store = WindowsBackupStore::default_location()?;
    prepare_restore_with(&store, backup_id)
}

/// Validate a backup and collect target conflicts using an injected store.
pub fn prepare_restore_with(
    store: &(impl BackupStore + ?Sized),
    backup_id: &str,
) -> Result<RestorePlan, AppError> {
    Ok(store.prepare_restore(backup_id)?)
}

/// Restore a backup with the standard store, requiring explicit overwrite consent.
pub fn restore_backup(
    backup_id: &str,
    overwrite_existing: bool,
) -> Result<RestoreReport, AppError> {
    let store = WindowsBackupStore::default_location()?;
    restore_backup_with(&store, backup_id, overwrite_existing)
}

/// Restore a backup using an injected store.
///
/// Target conflicts are rejected unless `overwrite_existing` is true. The
/// platform store re-validates the manifest and payload before modifying
/// anything.
pub fn restore_backup_with(
    store: &(impl BackupStore + ?Sized),
    backup_id: &str,
    overwrite_existing: bool,
) -> Result<RestoreReport, AppError> {
    let plan = store.prepare_restore(backup_id)?;
    if plan.has_conflicts() && !overwrite_existing {
        return Err(AppError::RestoreConflict {
            count: plan.conflict_count(),
        });
    }
    Ok(store.restore(backup_id, overwrite_existing)?)
}

/// Restore only the selected targets from a backup using the standard store.
pub fn restore_backup_selected(
    backup_id: &str,
    targets: &[LeftoverTarget],
    overwrite_existing: bool,
) -> Result<RestoreReport, AppError> {
    let store = WindowsBackupStore::default_location()?;
    restore_backup_selected_with(&store, backup_id, targets, overwrite_existing)
}

/// Restore selected targets using an injected store.
///
/// Conflicts among the selected targets are rejected unless
/// `overwrite_existing` is true. Targets that are not in the manifest are
/// rejected by the platform store.
pub fn restore_backup_selected_with(
    store: &(impl BackupStore + ?Sized),
    backup_id: &str,
    targets: &[LeftoverTarget],
    overwrite_existing: bool,
) -> Result<RestoreReport, AppError> {
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let plan = store.prepare_restore(backup_id)?;
    let conflicts = plan
        .items
        .iter()
        .filter(|item| item.exists && targets.contains(&item.target))
        .count();
    if conflicts > 0 && !overwrite_existing {
        return Err(AppError::RestoreConflict { count: conflicts });
    }
    Ok(store.restore_selected(backup_id, targets, overwrite_existing)?)
}

/// Delete a backup from the standard quarantine.
pub fn delete_backup(backup_id: &str) -> Result<(), AppError> {
    let store = WindowsBackupStore::default_location()?;
    delete_backup_with(&store, backup_id)
}

/// Delete a backup using an injected store.
pub fn delete_backup_with(
    store: &(impl BackupStore + ?Sized),
    backup_id: &str,
) -> Result<(), AppError> {
    Ok(store.delete_backup(backup_id)?)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use parking_lot::Mutex;
    use unis_core::{
        BackupEntry, BackupPayload, ClassifiedLeftover, LeftoverCandidate, LeftoverClass,
        LeftoverReason, LeftoverReport, LeftoverSource, LeftoverTarget, OccupancyUnknownReason,
        OccupierKind, OccupyingProcess, OwnershipEvidence, PathFacts, PathInspection, RegistryHive,
        RegistryKeyRef, RegistryView,
    };
    use unis_platform::{
        BackupCancellation as PlatformBackupCancellation, BackupObserver, BackupPhase,
        BackupProgress, BackupRunOutcome, PlatformError, RestorePlanItem,
    };

    use super::*;

    struct FakeChecker {
        inspections: Vec<PathInspection>,
        requests: Mutex<Vec<Vec<PathBuf>>>,
    }

    impl FakeChecker {
        fn new(inspections: Vec<PathInspection>) -> Self {
            Self {
                inspections,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl OccupancyChecker for FakeChecker {
        fn inspect(&self, paths: &[PathBuf]) -> Vec<PathInspection> {
            self.requests.lock().push(paths.to_vec());
            self.inspections
                .iter()
                .filter(|inspection| paths.contains(&inspection.path))
                .cloned()
                .collect()
        }
    }

    struct FakeStore {
        backups: Mutex<Vec<BackupRequest>>,
        restore_calls: Mutex<Vec<(String, bool)>>,
        restore_selected_calls: Mutex<Vec<(String, Vec<LeftoverTarget>, bool)>>,
        deleted: Mutex<Vec<String>>,
        plan: RestorePlan,
        manifest: BackupManifest,
    }

    impl FakeStore {
        fn new() -> Self {
            let manifest = BackupManifest::new("1700000000-contoso", 1_700_000_000);
            Self {
                backups: Mutex::new(Vec::new()),
                restore_calls: Mutex::new(Vec::new()),
                restore_selected_calls: Mutex::new(Vec::new()),
                deleted: Mutex::new(Vec::new()),
                plan: RestorePlan {
                    manifest: manifest.clone(),
                    items: Vec::new(),
                },
                manifest,
            }
        }
    }

    impl BackupStore for FakeStore {
        fn root(&self) -> &Path {
            Path::new(r"C:\Sandbox\backups")
        }

        fn backup(&self, request: &BackupRequest) -> Result<BackupRunOutcome, PlatformError> {
            self.backups.lock().push(request.clone());
            let mut manifest = self.manifest.clone();
            manifest.app_id = request.app_id.clone();
            manifest.app_name = request.app_name.clone();
            manifest.entries = request
                .targets
                .iter()
                .enumerate()
                .map(|(index, target)| BackupEntry {
                    target: target.clone(),
                    captured_at: 1_700_000_000,
                    payload: BackupPayload::File {
                        stored_path: format!("files/{:04}", index + 1),
                        size_bytes: 0,
                        sha256: unis_core::sha256_hex(b""),
                        modified_unix: None,
                    },
                })
                .collect();
            Ok(BackupRunOutcome::Completed {
                manifest,
                skipped_targets: 0,
            })
        }

        fn list_backups(&self) -> Result<Vec<BackupSummary>, PlatformError> {
            Ok(vec![self.manifest.summary()])
        }

        fn load_manifest(&self, backup_id: &str) -> Result<BackupManifest, PlatformError> {
            (backup_id == self.manifest.id)
                .then(|| self.manifest.clone())
                .ok_or(PlatformError::BackupNotFound)
        }

        fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, PlatformError> {
            if backup_id == self.plan.manifest.id {
                Ok(self.plan.clone())
            } else {
                Err(PlatformError::BackupNotFound)
            }
        }

        fn restore(
            &self,
            backup_id: &str,
            overwrite_existing: bool,
        ) -> Result<RestoreReport, PlatformError> {
            self.restore_calls
                .lock()
                .push((backup_id.to_string(), overwrite_existing));
            Ok(RestoreReport {
                backup_id: backup_id.to_string(),
                restored_count: self.plan.items.len(),
                overwritten_count: if overwrite_existing {
                    self.plan.conflict_count()
                } else {
                    0
                },
            })
        }

        fn restore_selected(
            &self,
            backup_id: &str,
            targets: &[LeftoverTarget],
            overwrite_existing: bool,
        ) -> Result<RestoreReport, PlatformError> {
            self.restore_selected_calls.lock().push((
                backup_id.to_string(),
                targets.to_vec(),
                overwrite_existing,
            ));
            Ok(RestoreReport {
                backup_id: backup_id.to_string(),
                restored_count: targets.len(),
                overwritten_count: 0,
            })
        }

        fn delete_backup(&self, backup_id: &str) -> Result<(), PlatformError> {
            self.deleted.lock().push(backup_id.to_string());
            Ok(())
        }
    }

    fn fs(path: &str) -> LeftoverTarget {
        LeftoverTarget::FileSystem(PathBuf::from(path))
    }

    fn registry_key() -> LeftoverTarget {
        LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        ))
    }

    fn classified(
        target: LeftoverTarget,
        classification: LeftoverClass,
        source: LeftoverSource,
        reason: LeftoverReason,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership: OwnershipEvidence::RegisteredInstallLocation,
                path_facts: Some(PathFacts::default()),
            },
            classification,
            reason,
            observed_size_bytes: None,
        }
    }

    fn preview_session() -> LeftoverPreviewSession {
        let report = LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: vec![
                classified(
                    fs(r"C:\Program Files\Contoso"),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::InstallLocation,
                    LeftoverReason::RegisteredInstallLocation,
                ),
                classified(
                    fs(r"C:\Program Files\Contoso\cache.bin"),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::InstallLocation,
                    LeftoverReason::RegisteredInstallLocation,
                ),
                classified(
                    registry_key(),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::UninstallRegistryKey,
                    LeftoverReason::RegisteredUninstallKey,
                ),
                classified(
                    fs(r"C:\Users\Contoso\AppData\Local\Contoso"),
                    LeftoverClass::NeedsReview,
                    LeftoverSource::ApplicationData,
                    LeftoverReason::NameMatchRequiresReview,
                ),
            ],
            diff: None,
        };
        LeftoverPreviewSession::from_report(&report)
    }

    fn process() -> OccupyingProcess {
        OccupyingProcess {
            process_id: 42,
            start_time_ticks: 7,
            app_name: "Contoso.exe".to_string(),
            service_name: None,
            kind: OccupierKind::MainWindow,
            restartable: false,
        }
    }

    #[test]
    fn backs_up_normalized_selection_after_occupancy_check() {
        let session = preview_session();
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            Vec::new(),
            false,
            None,
        )]);
        let store = FakeStore::new();

        let outcome = backup_selected_leftovers_with(&session, &checker, &store).expect("backup");
        let CleanupOutcome::Completed {
            manifest,
            skipped_targets,
            blocked_targets,
        } = outcome
        else {
            panic!("expected a completed cleanup");
        };
        assert_eq!(skipped_targets, 0);
        assert!(blocked_targets.is_empty());

        assert_eq!(
            *checker.requests.lock(),
            vec![vec![PathBuf::from(r"C:\Program Files\Contoso")]]
        );
        let requests = store.backups.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].app_id.as_deref(),
            Some("registry:hkcu:64:Contoso")
        );
        assert_eq!(requests[0].app_name.as_deref(), Some("Contoso Editor"));
        assert_eq!(requests[0].targets.len(), 2);
        assert_eq!(requests[0].targets[0], fs(r"C:\Program Files\Contoso"));
        assert_eq!(requests[0].targets[1], registry_key());
        assert_eq!(manifest.app_name.as_deref(), Some("Contoso Editor"));
        assert_eq!(manifest.entries.len(), 2);
    }

    #[test]
    fn skips_occupied_or_unknown_targets_and_backs_up_the_rest() {
        for (inspection, expected_state) in [
            (
                PathInspection::inspected(
                    r"C:\Program Files\Contoso",
                    vec![process()],
                    false,
                    None,
                ),
                OccupancyState::Occupied {
                    processes: vec![process()],
                    directory_in_use: false,
                },
            ),
            (
                PathInspection::failed(
                    r"C:\Program Files\Contoso",
                    OccupancyUnknownReason::AccessDenied,
                ),
                OccupancyState::Unknown {
                    reason: OccupancyUnknownReason::AccessDenied,
                },
            ),
        ] {
            let session = preview_session();
            let checker = FakeChecker::new(vec![inspection]);
            let store = FakeStore::new();
            let outcome =
                backup_selected_leftovers_with(&session, &checker, &store).expect("backup");
            let CleanupOutcome::Completed {
                manifest,
                skipped_targets,
                blocked_targets,
            } = outcome
            else {
                panic!("expected a completed cleanup");
            };
            assert_eq!(skipped_targets, 0);
            assert_eq!(blocked_targets.len(), 1);
            assert_eq!(blocked_targets[0].target, fs(r"C:\Program Files\Contoso"));
            assert_eq!(blocked_targets[0].state, expected_state);
            assert_eq!(manifest.entries.len(), 1);
            let requests = store.backups.lock();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].targets, vec![registry_key()]);
        }
    }

    #[test]
    fn returns_blocked_without_invoking_the_store_when_every_target_is_blocked() {
        let mut session = preview_session();
        session.clear_selection();
        session
            .set_selected(&fs(r"C:\Program Files\Contoso").sort_key(), true)
            .expect("select occupied target");
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            vec![process()],
            false,
            None,
        )]);
        let store = FakeStore::new();

        let outcome =
            backup_selected_leftovers_with(&session, &checker, &store).expect("blocked cleanup");

        let CleanupOutcome::Blocked { blocked_targets } = outcome else {
            panic!("expected a blocked cleanup");
        };
        assert_eq!(blocked_targets.len(), 1);
        assert_eq!(blocked_targets[0].target, fs(r"C:\Program Files\Contoso"));
        assert!(store.backups.lock().is_empty());
    }

    #[test]
    fn rejects_empty_selections_without_invoking_ports() {
        let mut session = preview_session();
        session.clear_selection();
        let checker = FakeChecker::new(Vec::new());
        let store = FakeStore::new();
        assert!(matches!(
            backup_selected_leftovers_with(&session, &checker, &store),
            Err(AppError::NoTargetsSelected)
        ));
        assert!(checker.requests.lock().is_empty());
        assert!(store.backups.lock().is_empty());
    }

    #[test]
    fn selected_restore_only_requires_overwrite_for_selected_conflicts() {
        let mut store = FakeStore::new();
        let first = fs(r"C:\Program Files\Contoso");
        let second = fs(r"C:\ProgramData\Contoso");
        store.plan = RestorePlan {
            manifest: store.manifest.clone(),
            items: vec![
                RestorePlanItem {
                    target: first.clone(),
                    exists: false,
                },
                RestorePlanItem {
                    target: second.clone(),
                    exists: true,
                },
            ],
        };
        let report = restore_backup_selected_with(
            &store,
            &store.manifest.id,
            std::slice::from_ref(&first),
            false,
        )
        .expect("selected restore without conflicts");
        assert_eq!(report.restored_count, 1);
        assert!(matches!(
            restore_backup_selected_with(
                &store,
                &store.manifest.id,
                std::slice::from_ref(&second),
                false
            ),
            Err(AppError::RestoreConflict { count: 1 })
        ));
        assert!(matches!(
            restore_backup_selected_with(&store, &store.manifest.id, &[], false),
            Err(AppError::NoTargetsSelected)
        ));

        restore_backup_selected_with(
            &store,
            &store.manifest.id,
            std::slice::from_ref(&second),
            true,
        )
        .expect("overwrite selected restore");
        let calls = store.restore_selected_calls.lock();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, vec![first]);
        assert_eq!(calls[1].1, vec![second]);
        assert!(calls[1].2);
    }

    #[test]
    fn restore_requires_explicit_overwrite_for_conflicts() {
        let mut store = FakeStore::new();
        let target = fs(r"C:\Program Files\Contoso");
        store.plan = RestorePlan {
            manifest: store.manifest.clone(),
            items: vec![RestorePlanItem {
                target,
                exists: true,
            }],
        };
        assert!(matches!(
            restore_backup_with(&store, &store.manifest.id, false),
            Err(AppError::RestoreConflict { count: 1 })
        ));
        assert!(store.restore_calls.lock().is_empty());

        let report =
            restore_backup_with(&store, &store.manifest.id, true).expect("overwrite restore");
        assert_eq!(report.overwritten_count, 1);
        assert_eq!(
            *store.restore_calls.lock(),
            vec![(store.manifest.id.clone(), true)]
        );
    }

    #[test]
    fn lists_prepares_and_deletes_backups_through_the_store() {
        let store = FakeStore::new();
        assert_eq!(list_backups_with(&store).expect("list").len(), 1);
        let plan = prepare_restore_with(&store, &store.manifest.id).expect("prepare");
        assert_eq!(plan.manifest.id, store.manifest.id);
        delete_backup_with(&store, &store.manifest.id).expect("delete");
        assert_eq!(*store.deleted.lock(), vec![store.manifest.id.clone()]);
    }

    #[derive(Default)]
    struct RecordingObserver {
        progress: Vec<CleanupProgress>,
        cancel_after_captured: Option<usize>,
    }

    impl CleanupObserver for RecordingObserver {
        fn progress(&mut self, progress: CleanupProgress) {
            self.progress.push(progress);
        }

        fn should_cancel(&self) -> bool {
            self.cancel_after_captured.is_some_and(|threshold| {
                self.progress.iter().any(|progress| {
                    progress.phase == CleanupPhase::Capturing
                        && progress.completed_targets >= threshold
                })
            })
        }
    }

    struct ObservedStore {
        fake: FakeStore,
        requests: Mutex<Vec<BackupRequest>>,
        rollback_complete: bool,
        skipped_targets: usize,
    }

    impl ObservedStore {
        fn new() -> Self {
            Self {
                fake: FakeStore::new(),
                requests: Mutex::new(Vec::new()),
                rollback_complete: true,
                skipped_targets: 0,
            }
        }
    }

    impl BackupStore for ObservedStore {
        fn root(&self) -> &Path {
            self.fake.root()
        }

        fn backup(&self, _request: &BackupRequest) -> Result<BackupRunOutcome, PlatformError> {
            panic!("observed cleanup must use the observer-aware backup path")
        }

        fn backup_with_observer(
            &self,
            request: &BackupRequest,
            observer: &mut dyn BackupObserver,
        ) -> Result<BackupRunOutcome, PlatformError> {
            self.requests.lock().push(request.clone());
            let total = request.targets.len();
            for progress in [
                BackupProgress {
                    phase: BackupPhase::Capturing,
                    completed_targets: 0,
                    total_targets: total,
                },
                BackupProgress {
                    phase: BackupPhase::Capturing,
                    completed_targets: 1,
                    total_targets: total,
                },
            ] {
                observer.progress(progress);
                if observer.should_cancel() {
                    return Ok(BackupRunOutcome::Cancelled(PlatformBackupCancellation {
                        phase: BackupPhase::Capturing,
                        completed_targets: 1,
                        total_targets: total,
                        rolled_back: self.rollback_complete,
                    }));
                }
            }
            Ok(BackupRunOutcome::Completed {
                manifest: self.fake.manifest.clone(),
                skipped_targets: self.skipped_targets,
            })
        }

        fn list_backups(&self) -> Result<Vec<BackupSummary>, PlatformError> {
            self.fake.list_backups()
        }

        fn load_manifest(&self, backup_id: &str) -> Result<BackupManifest, PlatformError> {
            self.fake.load_manifest(backup_id)
        }

        fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, PlatformError> {
            self.fake.prepare_restore(backup_id)
        }

        fn restore(
            &self,
            backup_id: &str,
            overwrite_existing: bool,
        ) -> Result<RestoreReport, PlatformError> {
            self.fake.restore(backup_id, overwrite_existing)
        }

        fn delete_backup(&self, backup_id: &str) -> Result<(), PlatformError> {
            self.fake.delete_backup(backup_id)
        }
    }

    fn free_checker() -> FakeChecker {
        FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            Vec::new(),
            false,
            None,
        )])
    }

    #[test]
    fn observed_cleanup_completes_and_reports_occupancy_progress() {
        let session = preview_session();
        let checker = free_checker();
        let store = FakeStore::new();
        let mut observer = RecordingObserver::default();

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cleanup");

        assert!(matches!(
            outcome,
            CleanupOutcome::Completed {
                manifest,
                skipped_targets: 0,
                ..
            } if manifest.entries.len() == 2
        ));
        assert_eq!(
            observer.progress,
            vec![CleanupProgress {
                phase: CleanupPhase::CheckingOccupancy,
                completed_targets: 0,
                total_targets: 2,
            }]
        );
        assert_eq!(store.backups.lock().len(), 1);
    }

    #[test]
    fn observed_cleanup_forwards_platform_progress_and_cancellation() {
        let session = preview_session();
        let checker = free_checker();
        let store = ObservedStore::new();
        let mut observer = RecordingObserver {
            cancel_after_captured: Some(1),
            ..RecordingObserver::default()
        };

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cancelled cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::Capturing,
                completed_targets: 1,
                total_targets: 2,
                rolled_back: true,
                mode: CleanupMode::Backup,
            })
        );
        assert_eq!(
            observer.progress,
            vec![
                CleanupProgress {
                    phase: CleanupPhase::CheckingOccupancy,
                    completed_targets: 0,
                    total_targets: 2,
                },
                CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 0,
                    total_targets: 2,
                },
                CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 1,
                    total_targets: 2,
                },
            ]
        );
        let requests = store.requests.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].targets.len(), 2);
    }

    #[test]
    fn observed_cleanup_reports_incomplete_rollback_truthfully() {
        let session = preview_session();
        let checker = free_checker();
        let mut store = ObservedStore::new();
        store.rollback_complete = false;
        let mut observer = RecordingObserver {
            cancel_after_captured: Some(0),
            ..RecordingObserver::default()
        };

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cancelled cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::Capturing,
                completed_targets: 1,
                total_targets: 2,
                rolled_back: false,
                mode: CleanupMode::Backup,
            })
        );
    }

    #[test]
    fn observed_cleanup_cancels_before_occupancy_check() {
        struct AlwaysCancel;

        impl CleanupObserver for AlwaysCancel {
            fn should_cancel(&self) -> bool {
                true
            }
        }

        let session = preview_session();
        let checker = free_checker();
        let store = ObservedStore::new();
        let mut observer = AlwaysCancel;

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cancelled cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::CheckingOccupancy,
                completed_targets: 0,
                total_targets: 2,
                rolled_back: true,
                mode: CleanupMode::Backup,
            })
        );
        assert!(checker.requests.lock().is_empty());
        assert!(store.requests.lock().is_empty());
    }

    #[test]
    fn observed_cleanup_cancels_during_occupancy_check_without_starting_backup() {
        struct FlagChecker {
            flag: Arc<AtomicBool>,
            calls: Mutex<usize>,
        }

        impl OccupancyChecker for FlagChecker {
            fn inspect(&self, paths: &[PathBuf]) -> Vec<PathInspection> {
                *self.calls.lock() += 1;
                self.flag.store(true, Ordering::SeqCst);
                paths
                    .iter()
                    .map(|path| PathInspection::inspected(path.clone(), Vec::new(), false, None))
                    .collect()
            }
        }

        struct FlagObserver<'a> {
            flag: &'a AtomicBool,
            progress: Vec<CleanupProgress>,
        }

        impl CleanupObserver for FlagObserver<'_> {
            fn progress(&mut self, progress: CleanupProgress) {
                self.progress.push(progress);
            }

            fn should_cancel(&self) -> bool {
                self.flag.load(Ordering::SeqCst)
            }
        }

        let session = preview_session();
        let flag = Arc::new(AtomicBool::new(false));
        let checker = FlagChecker {
            flag: flag.clone(),
            calls: Mutex::new(0),
        };
        let store = ObservedStore::new();
        let mut observer = FlagObserver {
            flag: &flag,
            progress: Vec::new(),
        };

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cancelled cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::CheckingOccupancy,
                completed_targets: 0,
                total_targets: 2,
                rolled_back: true,
                mode: CleanupMode::Backup,
            })
        );
        assert_eq!(*checker.calls.lock(), 1);
        assert!(store.requests.lock().is_empty());
        assert_eq!(
            observer.progress,
            vec![CleanupProgress {
                phase: CleanupPhase::CheckingOccupancy,
                completed_targets: 0,
                total_targets: 2,
            }]
        );
    }

    #[test]
    fn observed_cleanup_skips_occupied_targets_and_backs_up_the_rest() {
        let session = preview_session();
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            vec![process()],
            false,
            None,
        )]);
        let store = ObservedStore::new();
        let mut observer = RecordingObserver::default();

        let result =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer);

        let CleanupOutcome::Completed {
            skipped_targets,
            blocked_targets,
            ..
        } = result.expect("partial cleanup")
        else {
            panic!("expected a completed cleanup");
        };
        assert_eq!(skipped_targets, 0);
        assert_eq!(blocked_targets.len(), 1);
        assert_eq!(blocked_targets[0].target, fs(r"C:\Program Files\Contoso"));
        let requests = store.requests.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].targets, vec![registry_key()]);
        assert_eq!(
            observer.progress,
            vec![
                CleanupProgress {
                    phase: CleanupPhase::CheckingOccupancy,
                    completed_targets: 0,
                    total_targets: 2,
                },
                CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 0,
                    total_targets: 1,
                },
                CleanupProgress {
                    phase: CleanupPhase::Capturing,
                    completed_targets: 1,
                    total_targets: 1,
                },
            ]
        );
    }

    #[test]
    fn observed_cleanup_reports_targets_that_disappeared() {
        let session = preview_session();
        let checker = free_checker();
        let mut store = ObservedStore::new();
        store.skipped_targets = 1;
        let mut observer = RecordingObserver::default();

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cleanup with a vanished target");

        assert_eq!(
            outcome,
            CleanupOutcome::Completed {
                manifest: store.fake.manifest.clone(),
                skipped_targets: 1,
                blocked_targets: Vec::new(),
            }
        );
    }

    #[test]
    fn observed_cleanup_succeeds_when_every_target_is_gone() {
        struct NothingLeftStore(FakeStore);

        impl BackupStore for NothingLeftStore {
            fn root(&self) -> &Path {
                self.0.root()
            }

            fn backup(&self, _request: &BackupRequest) -> Result<BackupRunOutcome, PlatformError> {
                Ok(BackupRunOutcome::NothingToDo)
            }

            fn list_backups(&self) -> Result<Vec<BackupSummary>, PlatformError> {
                self.0.list_backups()
            }

            fn load_manifest(&self, backup_id: &str) -> Result<BackupManifest, PlatformError> {
                self.0.load_manifest(backup_id)
            }

            fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, PlatformError> {
                self.0.prepare_restore(backup_id)
            }

            fn restore(
                &self,
                backup_id: &str,
                overwrite_existing: bool,
            ) -> Result<RestoreReport, PlatformError> {
                self.0.restore(backup_id, overwrite_existing)
            }

            fn delete_backup(&self, backup_id: &str) -> Result<(), PlatformError> {
                self.0.delete_backup(backup_id)
            }
        }

        let session = preview_session();
        let checker = free_checker();
        let store = NothingLeftStore(FakeStore::new());
        let mut observer = RecordingObserver::default();

        let outcome =
            backup_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cleanup with every target gone");

        assert_eq!(outcome, CleanupOutcome::NothingToDo);
    }

    struct FakeDirectStore {
        calls: Mutex<Vec<Vec<LeftoverTarget>>>,
        outcome: DirectDeleteOutcome,
    }

    impl FakeDirectStore {
        fn new(outcome: DirectDeleteOutcome) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                outcome,
            }
        }
    }

    impl DirectDeleteStore for FakeDirectStore {
        fn delete_targets(
            &self,
            targets: &[LeftoverTarget],
        ) -> Result<DirectDeleteOutcome, PlatformError> {
            self.calls.lock().push(targets.to_vec());
            Ok(self.outcome.clone())
        }

        fn delete_targets_with_observer(
            &self,
            targets: &[LeftoverTarget],
            observer: &mut dyn DirectDeleteObserver,
        ) -> Result<DirectDeleteOutcome, PlatformError> {
            self.calls.lock().push(targets.to_vec());
            let total_targets = targets.len();
            if observer.should_cancel() {
                return Ok(DirectDeleteOutcome::Cancelled {
                    completed_targets: 0,
                    total_targets,
                });
            }
            observer.progress(DirectDeleteProgress {
                completed_targets: 0,
                total_targets,
            });
            if let DirectDeleteOutcome::Completed {
                deleted_targets, ..
            } = &self.outcome
            {
                observer.progress(DirectDeleteProgress {
                    completed_targets: *deleted_targets,
                    total_targets,
                });
            }
            Ok(self.outcome.clone())
        }
    }

    #[test]
    fn permanent_cleanup_deletes_without_backup_and_reports_progress() {
        let session = preview_session();
        let checker = free_checker();
        let store = FakeDirectStore::new(DirectDeleteOutcome::Completed {
            deleted_targets: 2,
            skipped_targets: 0,
        });
        let mut observer = RecordingObserver::default();

        let outcome =
            delete_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("permanent cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Deleted {
                deleted_targets: 2,
                skipped_targets: 0,
                blocked_targets: Vec::new(),
            }
        );
        assert_eq!(store.calls.lock()[0].len(), 2);
        assert_eq!(
            observer.progress,
            vec![
                CleanupProgress {
                    phase: CleanupPhase::CheckingOccupancy,
                    completed_targets: 0,
                    total_targets: 2,
                },
                CleanupProgress {
                    phase: CleanupPhase::Deleting,
                    completed_targets: 0,
                    total_targets: 2,
                },
                CleanupProgress {
                    phase: CleanupPhase::Deleting,
                    completed_targets: 2,
                    total_targets: 2,
                },
            ]
        );
    }

    #[test]
    fn permanent_cleanup_skips_occupied_targets_and_deletes_the_rest() {
        let session = preview_session();
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\Program Files\Contoso",
            vec![process()],
            false,
            None,
        )]);
        let store = FakeDirectStore::new(DirectDeleteOutcome::Completed {
            deleted_targets: 1,
            skipped_targets: 0,
        });

        let result = delete_selected_leftovers_with(&session, &checker, &store);

        let CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
            blocked_targets,
        } = result.expect("partial permanent cleanup")
        else {
            panic!("expected a permanent cleanup result");
        };
        assert_eq!(deleted_targets, 1);
        assert_eq!(skipped_targets, 0);
        assert_eq!(blocked_targets.len(), 1);
        assert_eq!(blocked_targets[0].target, fs(r"C:\Program Files\Contoso"));
        assert_eq!(*store.calls.lock(), vec![vec![registry_key()]]);

        let mut only_blocked = preview_session();
        only_blocked.clear_selection();
        only_blocked
            .set_selected(&fs(r"C:\Program Files\Contoso").sort_key(), true)
            .expect("select occupied target");
        let store = FakeDirectStore::new(DirectDeleteOutcome::NothingToDo);
        let outcome = delete_selected_leftovers_with(&only_blocked, &checker, &store)
            .expect("blocked permanent cleanup");
        let CleanupOutcome::Blocked { blocked_targets } = outcome else {
            panic!("expected a blocked cleanup");
        };
        assert_eq!(blocked_targets.len(), 1);
        assert!(store.calls.lock().is_empty());
    }

    #[test]
    fn permanent_cleanup_reports_partial_failure_truthfully() {
        let session = preview_session();
        let checker = free_checker();
        let store = FakeDirectStore::new(DirectDeleteOutcome::Failed {
            deleted_targets: 1,
            skipped_targets: 0,
            error: Box::new(PlatformError::BackupIo),
        });
        let mut observer = RecordingObserver::default();

        let error =
            delete_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect_err("partial permanent cleanup must fail");

        assert!(matches!(
            error,
            AppError::PermanentDeleteFailed {
                deleted_targets: 1,
                skipped_targets: 0,
                ..
            }
        ));
        assert!(error.to_string().contains("permanently deleted 1 item"));
    }

    #[test]
    fn permanent_cleanup_cancellation_never_claims_rollback() {
        let session = preview_session();
        let checker = free_checker();
        let store = FakeDirectStore::new(DirectDeleteOutcome::Cancelled {
            completed_targets: 1,
            total_targets: 2,
        });
        let mut observer = RecordingObserver::default();

        let outcome =
            delete_selected_leftovers_observed_with(&session, &checker, &store, &mut observer)
                .expect("cancelled permanent cleanup");

        assert_eq!(
            outcome,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::Deleting,
                completed_targets: 1,
                total_targets: 2,
                rolled_back: false,
                mode: CleanupMode::Permanent,
            })
        );
    }

    struct FakeCleanupElevation {
        result: Result<ElevatedCleanupResponse, PlatformError>,
        requests: parking_lot::Mutex<Vec<ElevatedCleanupRequest>>,
    }

    impl FakeCleanupElevation {
        fn returning(result: Result<ElevatedCleanupResponse, PlatformError>) -> Self {
            Self {
                result,
                requests: parking_lot::Mutex::new(Vec::new()),
            }
        }
    }

    impl CleanupElevationBroker for FakeCleanupElevation {
        fn run_cleanup(
            &self,
            request: &ElevatedCleanupRequest,
        ) -> Result<ElevatedCleanupResponse, PlatformError> {
            self.requests.lock().push(request.clone());
            self.result.clone()
        }
    }

    #[test]
    fn targets_require_elevation_identifies_machine_paths_and_hklm() {
        let locations = SystemLocations {
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            ..SystemLocations::default()
        };

        assert!(targets_require_elevation(
            &[LeftoverTarget::FileSystem(PathBuf::from(
                r"C:\ProgramData\Contoso\Suite"
            ))],
            &locations
        ));
        assert!(targets_require_elevation(
            &[LeftoverTarget::RegistryKey(unis_core::RegistryKeyRef::new(
                RegistryHive::LocalMachine,
                unis_core::RegistryView::Registry32,
                r"Software\Contoso",
            ))],
            &locations
        ));
        assert!(!targets_require_elevation(
            &[LeftoverTarget::FileSystem(PathBuf::from(
                r"C:\Users\Contoso\AppData\Local\Contoso"
            ))],
            &locations
        ));
    }

    #[test]
    fn permanent_cleanup_elevates_machine_targets_and_handles_uac_cancel() {
        let locations = SystemLocations {
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            ..SystemLocations::default()
        };
        let report = unis_core::LeftoverReport {
            app_id: "scan:contoso".to_string(),
            app_name: "Contoso".to_string(),
            items: vec![unis_core::ClassifiedLeftover {
                candidate: unis_core::LeftoverCandidate::filesystem(
                    r"C:\ProgramData\Contoso\Suite",
                    unis_core::LeftoverSource::ApplicationData,
                    unis_core::OwnershipEvidence::UserConfirmed,
                    unis_core::PathFacts::default(),
                ),
                classification: unis_core::LeftoverClass::SafeToClean,
                reason: unis_core::LeftoverReason::UserConfirmed,
                observed_size_bytes: Some(128),
            }],
            diff: None,
        };
        let session = LeftoverPreviewSession::from_report(&report);
        let checker = FakeChecker::new(vec![PathInspection::inspected(
            r"C:\ProgramData\Contoso\Suite",
            Vec::new(),
            false,
            None,
        )]);
        let store = FakeDirectStore::new(DirectDeleteOutcome::NothingToDo);
        let broker =
            FakeCleanupElevation::returning(Ok(ElevatedCleanupResponse::PermanentDeleted {
                deleted_targets: 1,
                skipped_targets: 0,
            }));
        let mut observer = RecordingObserver::default();

        let outcome = delete_selected_leftovers_observed_with_elevation(
            &session,
            &checker,
            &store,
            &broker,
            false,
            PathBuf::from(r"C:\Users\Contoso\AppData\Local\unis\backups"),
            &locations,
            &mut observer,
        )
        .expect("elevated permanent delete");
        assert_eq!(
            outcome,
            CleanupOutcome::Deleted {
                deleted_targets: 1,
                skipped_targets: 0,
                blocked_targets: Vec::new(),
            }
        );
        assert_eq!(broker.requests.lock().len(), 1);
        assert_eq!(
            broker.requests.lock()[0].mode,
            ElevatedCleanupMode::Permanent
        );

        let cancelled_broker =
            FakeCleanupElevation::returning(Err(PlatformError::ElevationCancelled));
        let cancelled = delete_selected_leftovers_observed_with_elevation(
            &session,
            &checker,
            &store,
            &cancelled_broker,
            false,
            PathBuf::from(r"C:\Users\Contoso\AppData\Local\unis\backups"),
            &locations,
            &mut observer,
        )
        .expect("UAC cancel returns CleanupOutcome::Cancelled");
        assert_eq!(
            cancelled,
            CleanupOutcome::Cancelled(CleanupCancellation {
                phase: CleanupPhase::Deleting,
                completed_targets: 0,
                total_targets: 1,
                rolled_back: true,
                mode: CleanupMode::Permanent,
            })
        );
    }
}
