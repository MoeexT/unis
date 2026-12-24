//! Application use cases for quarantine backups and restores.

use unis_core::{BackupManifest, BackupSummary, normalize_backup_targets};
use unis_platform::{
    BackupRequest, BackupStore, OccupancyChecker, RestorePlan, RestoreReport, WindowsBackupStore,
    WindowsOccupancyChecker,
};

use crate::AppError;
use crate::leftover::LeftoverPreviewSession;
use crate::occupancy::check_occupancy_with;

/// Back up the currently selected leftovers using the standard locations.
pub fn backup_selected_leftovers(
    session: &LeftoverPreviewSession,
) -> Result<BackupManifest, AppError> {
    let store = WindowsBackupStore::default_location()?;
    backup_selected_leftovers_with(session, &WindowsOccupancyChecker::new(), &store)
}

/// Back up the selected leftovers after checking occupancy with injected ports.
pub fn backup_selected_leftovers_with(
    session: &LeftoverPreviewSession,
    checker: &(impl OccupancyChecker + ?Sized),
    store: &(impl BackupStore + ?Sized),
) -> Result<BackupManifest, AppError> {
    let targets = normalize_backup_targets(&session.selected_targets());
    if targets.is_empty() {
        return Err(AppError::NoTargetsSelected);
    }
    let occupancy = check_occupancy_with(&targets, checker);
    if occupancy.has_blockers() {
        return Err(AppError::OccupancyBlocked);
    }
    let preview = session.preview();
    let request = BackupRequest {
        app_id: Some(preview.app_id.clone()),
        app_name: Some(preview.app_name.clone()),
        targets,
    };
    Ok(store.backup(&request)?)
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

    use parking_lot::Mutex;
    use unis_core::{
        BackupEntry, BackupPayload, ClassifiedLeftover, LeftoverCandidate, LeftoverClass,
        LeftoverReason, LeftoverReport, LeftoverSource, LeftoverTarget, OccupancyUnknownReason,
        OccupierKind, OccupyingProcess, OwnershipEvidence, PathFacts, PathInspection, RegistryHive,
        RegistryKeyRef, RegistryView,
    };
    use unis_platform::{PlatformError, RestorePlanItem};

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

        fn backup(&self, request: &BackupRequest) -> Result<BackupManifest, PlatformError> {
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
            Ok(manifest)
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

        let manifest = backup_selected_leftovers_with(&session, &checker, &store).expect("backup");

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
    fn blocks_backup_for_occupied_or_unknown_targets() {
        for inspection in [
            PathInspection::inspected(r"C:\Program Files\Contoso", vec![process()], false, None),
            PathInspection::failed(
                r"C:\Program Files\Contoso",
                OccupancyUnknownReason::AccessDenied,
            ),
        ] {
            let session = preview_session();
            let checker = FakeChecker::new(vec![inspection]);
            let store = FakeStore::new();
            assert!(matches!(
                backup_selected_leftovers_with(&session, &checker, &store),
                Err(AppError::OccupancyBlocked)
            ));
            assert!(store.backups.lock().is_empty());
        }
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
}
