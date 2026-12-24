//! Application-level snapshot capture and leftover evaluation.

use unis_core::{
    InstalledApp, LeftoverCandidate, LeftoverPreview, LeftoverReport, LeftoverSelection,
    LeftoverSelectionError, LeftoverSelectionSummary, LeftoverTarget, SnapshotPlan,
    SystemLocations, UninstallSnapshot, build_snapshot_plan, evaluate_leftover_snapshots,
};
use unis_platform::{SnapshotSource, WindowsSnapshotSource, current_system_locations};

use crate::AppError;

/// The plan, resolved locations and baseline captured before an uninstall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverSnapshotSession {
    pub locations: SystemLocations,
    pub plan: SnapshotPlan,
    pub snapshot: UninstallSnapshot,
}

/// Interactive preview state derived from a classified leftover report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverPreviewSession {
    preview: LeftoverPreview,
    selection: LeftoverSelection,
}

impl LeftoverPreviewSession {
    pub fn from_report(report: &LeftoverReport) -> Self {
        let preview = LeftoverPreview::from_report(report);
        let selection = LeftoverSelection::for_preview(&preview);
        Self { preview, selection }
    }

    pub fn preview(&self) -> &LeftoverPreview {
        &self.preview
    }

    pub fn selection(&self) -> &LeftoverSelection {
        &self.selection
    }

    pub fn toggle(&mut self, key: &str) -> Result<bool, LeftoverSelectionError> {
        self.selection.toggle(&self.preview, key)
    }

    pub fn set_selected(
        &mut self,
        key: &str,
        selected: bool,
    ) -> Result<(), LeftoverSelectionError> {
        self.selection.set(&self.preview, key, selected)
    }

    pub fn reset_selection(&mut self) {
        self.selection.reset_to_defaults(&self.preview);
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    pub fn summary(&self) -> LeftoverSelectionSummary {
        self.selection.summary(&self.preview)
    }

    pub fn selected_targets(&self) -> Vec<LeftoverTarget> {
        self.selection.selected_targets(&self.preview)
    }
}

/// Build the snapshot plan using the current Windows known folders.
pub fn leftover_snapshot_plan(app: &InstalledApp) -> SnapshotPlan {
    let locations = current_system_locations();
    build_snapshot_plan(app, &locations)
}

/// Build the snapshot plan using injected locations.
pub fn leftover_snapshot_plan_with(
    app: &InstalledApp,
    locations: &SystemLocations,
) -> SnapshotPlan {
    build_snapshot_plan(app, locations)
}

/// Capture the pre-uninstall baseline using the real Windows snapshotter.
pub fn capture_leftover_session(app: &InstalledApp) -> Result<LeftoverSnapshotSession, AppError> {
    let locations = current_system_locations();
    capture_leftover_session_with(app, &locations, &WindowsSnapshotSource::new())
}

/// Capture the pre-uninstall baseline using injected locations and snapshotter.
pub fn capture_leftover_session_with(
    app: &InstalledApp,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverSnapshotSession, AppError> {
    let plan = build_snapshot_plan(app, locations);
    let snapshot = snapshotter.capture(&plan)?;
    Ok(LeftoverSnapshotSession {
        locations: locations.clone(),
        plan,
        snapshot,
    })
}

/// Capture the post-uninstall snapshot for the same plan.
pub fn capture_after_snapshot(
    before: &LeftoverSnapshotSession,
) -> Result<UninstallSnapshot, AppError> {
    capture_after_snapshot_with(before, &WindowsSnapshotSource::new())
}

/// Capture the post-uninstall snapshot with an injected snapshotter.
pub fn capture_after_snapshot_with(
    before: &LeftoverSnapshotSession,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<UninstallSnapshot, AppError> {
    Ok(snapshotter.capture(&before.plan)?)
}

/// Compare before/after snapshots and classify the observed leftovers.
pub fn compare_leftover_snapshots(
    app: &InstalledApp,
    before: &LeftoverSnapshotSession,
    after: &UninstallSnapshot,
    extra_candidates: &[LeftoverCandidate],
) -> LeftoverReport {
    evaluate_leftover_snapshots(
        app,
        &before.plan,
        &before.locations,
        Some(&before.snapshot),
        after,
        extra_candidates,
    )
}

/// Evaluate the captured snapshot without a pre-uninstall comparison.
pub fn evaluate_captured_leftovers(
    app: &InstalledApp,
    session: &LeftoverSnapshotSession,
    extra_candidates: &[LeftoverCandidate],
) -> LeftoverReport {
    evaluate_leftover_snapshots(
        app,
        &session.plan,
        &session.locations,
        None,
        &session.snapshot,
        extra_candidates,
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use parking_lot::Mutex;
    use unis_core::{
        AppSource, FilesystemKind, FilesystemSnapshotEntry, InstallScope, LeftoverCandidate,
        LeftoverClass, LeftoverSelectionError, LeftoverSource, LeftoverTarget, NormalizedPath,
        OwnershipEvidence, PathFacts, RegistryHive, RegistrySnapshotEntry, RegistryView,
        SnapshotTimestamp,
    };
    use unis_platform::{PlatformError, SnapshotSource};

    use super::*;

    struct FakeSnapshotter {
        result: Result<UninstallSnapshot, PlatformError>,
        plans: Mutex<Vec<SnapshotPlan>>,
    }

    impl FakeSnapshotter {
        fn with_snapshot(snapshot: UninstallSnapshot) -> Self {
            Self {
                result: Ok(snapshot),
                plans: Mutex::new(Vec::new()),
            }
        }

        fn failing(error: PlatformError) -> Self {
            Self {
                result: Err(error),
                plans: Mutex::new(Vec::new()),
            }
        }
    }

    impl SnapshotSource for FakeSnapshotter {
        fn capture(&self, plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError> {
            self.plans.lock().push(plan.clone());
            self.result.clone()
        }
    }

    fn locations() -> SystemLocations {
        SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Roaming")),
            user_profile: Some(PathBuf::from(r"C:\Users\Contoso")),
            documents: Some(PathBuf::from(r"C:\Users\Contoso\Documents")),
            desktop: Some(PathBuf::from(r"C:\Users\Contoso\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Contoso\Downloads")),
            public_desktop: Some(PathBuf::from(r"C:\Users\Public\Desktop")),
            start_menu: Some(PathBuf::from(
                r"C:\Users\Contoso\AppData\Roaming\Microsoft\Windows\Start Menu",
            )),
            common_start_menu: Some(PathBuf::from(
                r"C:\ProgramData\Microsoft\Windows\Start Menu",
            )),
        }
    }

    fn app() -> InstalledApp {
        InstalledApp {
            id: "registry:hkcu:64:Contoso".to_string(),
            name: "Contoso".to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        }
    }

    fn entry(path: &str, name: &str, reparse_point: bool) -> FilesystemSnapshotEntry {
        FilesystemSnapshotEntry {
            path: PathBuf::from(path),
            normalized_path: NormalizedPath::parse_str(path).expect("valid path"),
            kind: if name.ends_with(".exe") {
                FilesystemKind::File
            } else {
                FilesystemKind::Directory
            },
            size: u64::from(name.ends_with(".exe")) * 4,
            modified: Some(SnapshotTimestamp {
                seconds: 1,
                nanos: 0,
            }),
            reparse_point,
        }
    }

    #[test]
    fn captures_baseline_and_classifies_post_uninstall_leftovers() {
        let registry_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso";
        let registry_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            registry_path,
        );
        let mut before_snapshot = UninstallSnapshot::default();
        for item in [
            entry(r"C:\Program Files\Contoso", "root", false),
            entry(r"C:\Program Files\Contoso\app.exe", "app.exe", false),
        ] {
            before_snapshot
                .files
                .insert(item.normalized_path.clone(), item);
        }
        before_snapshot
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry.clone());

        let mut after_snapshot = UninstallSnapshot::default();
        for item in [
            entry(r"C:\Program Files\Contoso", "root", false),
            entry(r"C:\Program Files\Contoso\link", "link", true),
        ] {
            after_snapshot
                .files
                .insert(item.normalized_path.clone(), item);
        }
        after_snapshot
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry);

        let snapshotter = FakeSnapshotter::with_snapshot(before_snapshot);
        let session =
            capture_leftover_session_with(&app(), &locations(), &snapshotter).expect("session");

        assert_eq!(snapshotter.plans.lock().len(), 1);
        assert_eq!(snapshotter.plans.lock()[0], session.plan);
        assert_eq!(session.plan.registry.len(), 1);
        assert!(session.plan.paths.iter().any(|root| {
            root.source == LeftoverSource::InstallLocation
                && root.ownership == OwnershipEvidence::RegisteredInstallLocation
        }));

        let report = compare_leftover_snapshots(&app(), &session, &after_snapshot, &[]);

        assert_eq!(report.items.len(), 2);
        assert_eq!(report.count(LeftoverClass::Protected), 1);
        assert_eq!(report.count(LeftoverClass::SafeToClean), 1);
        assert_eq!(report.diff.expect("diff").removed_files.len(), 1);
    }

    #[test]
    fn captures_after_snapshot_with_the_same_plan() {
        let before = LeftoverSnapshotSession {
            locations: locations(),
            plan: leftover_snapshot_plan_with(&app(), &locations()),
            snapshot: UninstallSnapshot::default(),
        };
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());

        let after = capture_after_snapshot_with(&before, &snapshotter).expect("after");

        assert_eq!(*snapshotter.plans.lock(), vec![before.plan]);
        assert_eq!(after, UninstallSnapshot::default());
    }

    #[test]
    fn propagates_snapshot_errors() {
        let snapshotter = FakeSnapshotter::failing(PlatformError::SnapshotIo);
        let result = capture_leftover_session_with(&app(), &locations(), &snapshotter);
        assert!(matches!(
            result,
            Err(AppError::Platform(PlatformError::SnapshotIo))
        ));
    }

    #[test]
    fn evaluates_standalone_snapshot_without_diff() {
        let locations = locations();
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());
        let session =
            capture_leftover_session_with(&app(), &locations, &snapshotter).expect("session");

        let report = evaluate_captured_leftovers(&app(), &session, &[]);

        assert!(report.diff.is_none());
        assert!(report.items.is_empty());
    }

    #[test]
    fn preview_defaults_to_safe_leftovers_and_blocks_protected_selection() {
        let locations = locations();
        let app = app();
        let before = LeftoverSnapshotSession {
            locations: locations.clone(),
            plan: build_snapshot_plan(&app, &locations),
            snapshot: UninstallSnapshot::default(),
        };

        let mut after = UninstallSnapshot::default();
        let mut insert_file = |path: &str, kind: FilesystemKind, size: u64| {
            let entry = FilesystemSnapshotEntry {
                path: PathBuf::from(path),
                normalized_path: NormalizedPath::parse_str(path).expect("valid path"),
                kind,
                size,
                modified: None,
                reparse_point: false,
            };
            after.files.insert(entry.normalized_path.clone(), entry);
        };
        insert_file(r"C:\Program Files\Contoso", FilesystemKind::Directory, 0);
        insert_file(
            r"C:\Program Files\Contoso\leftover.dat",
            FilesystemKind::File,
            1024,
        );
        insert_file(
            r"C:\Program Files\Contoso\sub\cache.bin",
            FilesystemKind::File,
            512,
        );
        insert_file(
            r"C:\Users\Contoso\AppData\Local\Contoso",
            FilesystemKind::Directory,
            0,
        );
        insert_file(
            r"C:\Users\Contoso\AppData\Local\Contoso\cache.bin",
            FilesystemKind::File,
            256,
        );
        insert_file(r"C:\Windows\System32\Contoso", FilesystemKind::Directory, 0);
        insert_file(
            r"C:\Windows\System32\Contoso\stale.dll",
            FilesystemKind::File,
            64,
        );
        let registry_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso";
        let registry_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            registry_path,
        );
        after
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry);

        let extra = [LeftoverCandidate::filesystem(
            r"C:\Windows\System32\Contoso",
            LeftoverSource::InstallLocation,
            OwnershipEvidence::RegisteredInstallLocation,
            PathFacts::default(),
        )];
        let report = compare_leftover_snapshots(&app, &before, &after, &extra);

        assert_eq!(report.count(LeftoverClass::SafeToClean), 2);
        assert_eq!(report.count(LeftoverClass::NeedsReview), 1);
        assert_eq!(report.count(LeftoverClass::Protected), 1);
        let install_item = report
            .items
            .iter()
            .find(|item| {
                matches!(
                    &item.candidate.target,
                    LeftoverTarget::FileSystem(path) if path == &PathBuf::from(r"C:\Program Files\Contoso")
                )
            })
            .expect("install location leftover");
        assert_eq!(install_item.observed_size_bytes, Some(1536));

        let mut preview = LeftoverPreviewSession::from_report(&report);
        assert_eq!(preview.preview().items.len(), 4);
        let summary = preview.summary();
        assert_eq!(summary.selected_count, 2);
        assert_eq!(summary.selected_safe, 2);
        assert_eq!(summary.selected_review, 0);
        assert_eq!(summary.total_safe, 2);
        assert_eq!(summary.total_review, 1);
        assert_eq!(summary.total_protected, 1);
        assert_eq!(summary.selected_bytes, 1536);
        assert_eq!(preview.selected_targets().len(), 2);

        let protected_key = report
            .items
            .iter()
            .find(|item| item.classification == LeftoverClass::Protected)
            .map(|item| item.candidate.target.sort_key())
            .expect("protected leftover");
        assert_eq!(
            preview.set_selected(&protected_key, true),
            Err(LeftoverSelectionError::ProtectedItem(protected_key.clone()))
        );
        assert!(!preview.selection().is_selected(&protected_key));
        assert_eq!(preview.selected_targets().len(), 2);

        let review_key = report
            .items
            .iter()
            .find(|item| item.classification == LeftoverClass::NeedsReview)
            .map(|item| item.candidate.target.sort_key())
            .expect("review leftover");
        assert_eq!(preview.toggle(&review_key), Ok(true));
        let summary = preview.summary();
        assert_eq!(summary.selected_count, 3);
        assert_eq!(summary.selected_safe, 2);
        assert_eq!(summary.selected_review, 1);
        assert_eq!(summary.selected_bytes, 1792);
        assert_eq!(preview.selected_targets().len(), 3);

        preview.reset_selection();
        assert_eq!(preview.summary().selected_count, 2);
        assert_eq!(preview.summary().selected_bytes, 1536);
        preview.clear_selection();
        assert_eq!(preview.summary().selected_count, 0);
        assert_eq!(preview.summary().selected_bytes, 0);
        assert!(preview.selected_targets().is_empty());
    }
}
