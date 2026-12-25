//! Application-level snapshot capture and leftover evaluation.

use unis_core::{
    GLOBAL_SCAN_APP_ID, GLOBAL_SCAN_APP_NAME, InstalledApp, LeftoverCandidate, LeftoverPreview,
    LeftoverReport, LeftoverSelection, LeftoverSelectionError, LeftoverSelectionSummary,
    LeftoverTarget, OwnershipEvidence, RegistryHive, RegistryKeyRef, RegistryView, SnapshotDiff,
    SnapshotPlan, SystemLocations, UNINSTALL_REGISTRY_PATH, UninstallSnapshot,
    build_global_scan_plan, build_name_scan_plan, build_registry_scan_plan, build_snapshot_plan,
    evaluate_leftover_plan, evaluate_leftover_snapshots, extend_plan_with_discovered_registry,
    global_scan_roots, parse_registry_app_id, scan_search_terms, select_global_scan_names,
};
use unis_platform::{
    LeftoverLocationDiscovery, SnapshotSource, WindowsLeftoverLocationDiscovery,
    WindowsSnapshotSource, current_system_locations,
};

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
    diff: Option<SnapshotDiff>,
}

impl LeftoverPreviewSession {
    pub fn from_report(report: &LeftoverReport) -> Self {
        let preview = LeftoverPreview::from_report(report);
        let selection = LeftoverSelection::for_preview(&preview);
        Self {
            preview,
            selection,
            diff: report.diff.clone(),
        }
    }

    pub fn preview(&self) -> &LeftoverPreview {
        &self.preview
    }

    pub fn selection(&self) -> &LeftoverSelection {
        &self.selection
    }

    pub fn diff(&self) -> Option<&SnapshotDiff> {
        self.diff.as_ref()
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

    /// Re-apply the user's choices to a refreshed scan. Items that are gone keep
    /// nothing selected; items new to the refreshed scan keep their defaults.
    pub fn preserve_selection_from(&mut self, previous: &Self) {
        let choices: Vec<(String, bool)> = self
            .preview
            .items
            .iter()
            .filter(|item| item.is_selectable() && previous.preview.item(&item.key()).is_some())
            .map(|item| {
                let key = item.key();
                let selected = previous.selection.is_selected(&key);
                (key, selected)
            })
            .collect();
        for (key, selected) in choices {
            let _ = self.set_selected(&key, selected);
        }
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

fn extend_plan_with_registry_discovery(
    plan: &mut SnapshotPlan,
    names: &[String],
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
) -> Result<(), AppError> {
    let terms = scan_search_terms(names, plan);
    if terms.is_empty() {
        return Ok(());
    }
    let candidates = discovery.registry_candidates(&terms)?;
    extend_plan_with_discovered_registry(plan, &candidates, OwnershipEvidence::NameMatch);
    Ok(())
}

/// Capture the pre-uninstall baseline using the real Windows snapshotter.
pub fn capture_leftover_session(app: &InstalledApp) -> Result<LeftoverSnapshotSession, AppError> {
    let locations = current_system_locations();
    capture_leftover_session_with_discovery(
        app,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
    )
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

/// Capture the pre-uninstall baseline with injected discovery and snapshotter.
pub fn capture_leftover_session_with_discovery(
    app: &InstalledApp,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverSnapshotSession, AppError> {
    let mut plan = build_snapshot_plan(app, locations);
    extend_plan_with_registry_discovery(&mut plan, std::slice::from_ref(&app.name), discovery)?;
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

/// Scan the current leftover state of an installed application.
pub fn scan_leftovers(app: &InstalledApp) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_with_discovery(
        app,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
    )
}

/// Scan an installed application using injected locations and snapshotter.
pub fn scan_leftovers_with(
    app: &InstalledApp,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let plan = build_snapshot_plan(app, locations);
    let snapshot = snapshotter.capture(&plan)?;
    let report = evaluate_leftover_plan(&app.id, &app.name, &plan, locations, None, &snapshot, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan an installed application with injected leftover discovery.
pub fn scan_leftovers_with_discovery(
    app: &InstalledApp,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let mut plan = build_snapshot_plan(app, locations);
    extend_plan_with_registry_discovery(&mut plan, std::slice::from_ref(&app.name), discovery)?;
    let snapshot = snapshotter.capture(&plan)?;
    let report = evaluate_leftover_plan(&app.id, &app.name, &plan, locations, None, &snapshot, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Capture the pre-uninstall baseline, ignoring read-only capture failures so
/// an unavailable snapshot never blocks the uninstall itself.
pub fn try_capture_leftover_session(app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
    let locations = current_system_locations();
    capture_leftover_session_with_discovery(
        app,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
    )
    .ok()
}

/// Capture the pre-uninstall baseline with injected collaborators, returning
/// `None` instead of an error when the snapshot cannot be taken.
pub fn try_capture_leftover_session_with(
    app: &InstalledApp,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Option<LeftoverSnapshotSession> {
    capture_leftover_session_with(app, locations, snapshotter).ok()
}

/// Scan leftovers after an uninstall, comparing against the pre-uninstall
/// baseline when one was captured.
pub fn scan_leftovers_after_uninstall(
    app: &InstalledApp,
    before: Option<&LeftoverSnapshotSession>,
) -> Result<LeftoverPreviewSession, AppError> {
    let Some(before) = before else {
        return scan_leftovers(app);
    };
    let after = capture_after_snapshot_with(before, &WindowsSnapshotSource::new())?;
    let report = compare_leftover_snapshots(app, before, &after, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan leftovers after an uninstall with injected collaborators.
///
/// With a baseline the after snapshot uses the same plan and the report keeps
/// the snapshot diff; without one this falls back to a standalone scan.
pub fn scan_leftovers_after_uninstall_with(
    app: &InstalledApp,
    before: Option<&LeftoverSnapshotSession>,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let Some(before) = before else {
        return scan_leftovers_with(app, locations, snapshotter);
    };
    let after = capture_after_snapshot_with(before, snapshotter)?;
    let report = compare_leftover_snapshots(app, before, &after, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan leftovers for an application that is no longer listed as installed.
///
/// A registry application id restores the uninstall key candidate; any other
/// target is treated as a folder name, so every result needs explicit review.
pub fn scan_leftovers_by_target(target: &str) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_by_target_with_discovery(
        target,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
    )
}

/// Scan a former application target using injected locations and snapshotter.
pub fn scan_leftovers_by_target_with(
    target: &str,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let trimmed = target.trim();
    let (app_id, app_name, plan) = if let Some((hive, view, key)) = parse_registry_app_id(trimmed) {
        let plan = build_registry_scan_plan(hive, view, &key, locations);
        (trimmed.to_string(), key, plan)
    } else {
        let plan = build_name_scan_plan(trimmed, locations);
        (
            format!("scan:{}", trimmed.to_lowercase()),
            trimmed.to_string(),
            plan,
        )
    };
    let snapshot = if plan.is_empty() {
        UninstallSnapshot::default()
    } else {
        snapshotter.capture(&plan)?
    };
    let report = evaluate_leftover_plan(&app_id, &app_name, &plan, locations, None, &snapshot, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan a former application target with injected discovery and snapshotter.
pub fn scan_leftovers_by_target_with_discovery(
    target: &str,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let trimmed = target.trim();
    let (app_id, app_name, mut plan) =
        if let Some((hive, view, key)) = parse_registry_app_id(trimmed) {
            let plan = build_registry_scan_plan(hive, view, &key, locations);
            (trimmed.to_string(), key, plan)
        } else {
            let plan = build_name_scan_plan(trimmed, locations);
            (
                format!("scan:{}", trimmed.to_lowercase()),
                trimmed.to_string(),
                plan,
            )
        };
    extend_plan_with_registry_discovery(&mut plan, std::slice::from_ref(&app_name), discovery)?;
    let snapshot = if plan.is_empty() {
        UninstallSnapshot::default()
    } else {
        snapshotter.capture(&plan)?
    };
    let report = evaluate_leftover_plan(&app_id, &app_name, &plan, locations, None, &snapshot, &[]);
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan allowed install and app data locations on this PC for leftovers of
/// applications that are no longer installed.
pub fn scan_global_leftovers() -> Result<LeftoverPreviewSession, AppError> {
    let installed = crate::list_installed()?;
    let locations = current_system_locations();
    scan_global_leftovers_with(
        &installed,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
    )
}

/// Run a global leftover scan with injected installed apps, locations, folder
/// discovery, and snapshot capture.
pub fn scan_global_leftovers_with(
    installed: &[InstalledApp],
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let mut discovered = Vec::new();
    for root in global_scan_roots(locations) {
        discovered.extend(discovery.child_directories(&root)?);
    }
    for (hive, view) in [
        (RegistryHive::LocalMachine, RegistryView::Registry64),
        (RegistryHive::LocalMachine, RegistryView::Registry32),
        (RegistryHive::CurrentUser, RegistryView::Registry64),
    ] {
        let key = RegistryKeyRef::new(hive, view, UNINSTALL_REGISTRY_PATH);
        discovered.extend(discovery.registry_subkey_names(&key)?);
    }
    let names = select_global_scan_names(installed, &discovered);
    let mut plan = build_global_scan_plan(installed, &discovered, locations);
    extend_plan_with_registry_discovery(&mut plan, &names, discovery)?;
    let snapshot = if plan.is_empty() {
        UninstallSnapshot::default()
    } else {
        snapshotter.capture(&plan)?
    };
    let report = evaluate_leftover_plan(
        GLOBAL_SCAN_APP_ID,
        GLOBAL_SCAN_APP_NAME,
        &plan,
        locations,
        None,
        &snapshot,
        &[],
    );
    Ok(LeftoverPreviewSession::from_report(&report))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::path::{Path, PathBuf};

    use parking_lot::Mutex;
    use unis_core::{
        AppSource, ClassifiedLeftover, FilesystemKind, FilesystemSnapshotEntry, InstallScope,
        LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport, LeftoverSelectionError,
        LeftoverSource, LeftoverTarget, NormalizedPath, OwnershipEvidence, PathFacts, RegistryHive,
        RegistryScanCandidate, RegistrySnapshotEntry, RegistryView, SnapshotTimestamp,
    };
    use unis_platform::{LeftoverLocationDiscovery, PlatformError, SnapshotSource};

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

    struct SequenceSnapshotter {
        results: Mutex<VecDeque<Result<UninstallSnapshot, PlatformError>>>,
        plans: Mutex<Vec<SnapshotPlan>>,
    }

    impl SequenceSnapshotter {
        fn new(results: Vec<Result<UninstallSnapshot, PlatformError>>) -> Self {
            Self {
                results: Mutex::new(results.into()),
                plans: Mutex::new(Vec::new()),
            }
        }
    }

    impl SnapshotSource for SequenceSnapshotter {
        fn capture(&self, plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError> {
            self.plans.lock().push(plan.clone());
            self.results
                .lock()
                .pop_front()
                .unwrap_or(Err(PlatformError::SnapshotIo))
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
        assert!(session.plan.registry.iter().any(|root| {
            root.source == LeftoverSource::UninstallRegistryKey
                && root.ownership == OwnershipEvidence::RegisteredUninstallEntry
                && root.key.key_id().as_deref()
                    == Some(
                        "hkcu:64:key:software\\microsoft\\windows\\currentversion\\uninstall\\contoso",
                    )
        }));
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
    fn scans_after_uninstall_with_the_same_plan_and_keeps_the_snapshot_diff() {
        let locations = locations();
        let app = app();
        let registry_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso";
        let registry_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            registry_path,
        );
        let mut before = UninstallSnapshot::default();
        for item in [
            entry(r"C:\Program Files\Contoso", "root", false),
            entry(r"C:\Program Files\Contoso\app.exe", "app.exe", false),
        ] {
            before.files.insert(item.normalized_path.clone(), item);
        }
        before
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry.clone());
        let mut after = UninstallSnapshot::default();
        for item in [
            entry(r"C:\Program Files\Contoso", "root", false),
            entry(r"C:\Program Files\Contoso\link", "link", true),
        ] {
            after.files.insert(item.normalized_path.clone(), item);
        }
        after
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry);

        let snapshotter = SequenceSnapshotter::new(vec![Ok(before.clone()), Ok(after)]);
        let baseline =
            capture_leftover_session_with(&app, &locations, &snapshotter).expect("baseline");
        let preview =
            scan_leftovers_after_uninstall_with(&app, Some(&baseline), &locations, &snapshotter)
                .expect("after scan");

        let plans = snapshotter.plans.lock();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0], plans[1]);
        assert_eq!(plans[1], baseline.plan);
        assert_eq!(preview.preview().items.len(), 2);
        let diff = preview.diff().expect("snapshot diff");
        assert_eq!(diff.removed_count(), 1);
        assert_eq!(diff.added_count(), 1);
        assert_eq!(diff.changed_count(), 0);
        assert_eq!(
            diff.removed_files[0].path,
            PathBuf::from(r"C:\Program Files\Contoso\app.exe")
        );
    }

    #[test]
    fn scans_after_uninstall_without_baseline_falls_back_to_standalone_scan() {
        let locations = locations();
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());

        let preview = scan_leftovers_after_uninstall_with(&app(), None, &locations, &snapshotter)
            .expect("standalone scan");

        assert_eq!(snapshotter.plans.lock().len(), 1);
        assert!(preview.diff().is_none());
    }

    #[test]
    fn baseline_capture_failure_returns_none_without_aborting() {
        let locations = locations();
        let snapshotter = FakeSnapshotter::failing(PlatformError::SnapshotIo);

        assert!(try_capture_leftover_session_with(&app(), &locations, &snapshotter).is_none());
        assert_eq!(snapshotter.plans.lock().len(), 1);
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

    #[test]
    fn scans_installed_app_into_default_selection() {
        let locations = locations();
        let app = app();
        let mut snapshot = UninstallSnapshot::default();
        for path in [
            r"C:\Program Files\Contoso",
            r"C:\Program Files\Contoso\app.exe",
            r"C:\Users\Contoso\AppData\Local\Contoso",
        ] {
            let entry = entry(path, "app.exe", false);
            snapshot.files.insert(entry.normalized_path.clone(), entry);
        }
        let registry_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso";
        let registry_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            registry_path,
        );
        snapshot
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let mut session =
            scan_leftovers_with(&app, &locations, &snapshotter).expect("scan session");

        assert_eq!(snapshotter.plans.lock().len(), 1);
        let summary = session.summary();
        assert_eq!(summary.total_safe, 2);
        assert_eq!(summary.total_review, 1);
        assert_eq!(summary.selected_count, 2);
        assert_eq!(summary.selected_review, 0);
        let review_key = session
            .preview()
            .items_in(LeftoverClass::NeedsReview)
            .next()
            .expect("review item")
            .key();
        assert_eq!(session.set_selected(&review_key, true), Ok(()));
        assert_eq!(session.summary().selected_count, 3);
    }

    #[test]
    fn scans_uninstalled_name_and_registry_id_as_candidates() {
        let locations = locations();
        let mut snapshot = UninstallSnapshot::default();
        for path in [
            r"C:\Program Files\Contoso",
            r"C:\Program Files\Contoso\app.exe",
            r"C:\Users\Contoso\AppData\Local\Contoso",
        ] {
            let entry = entry(path, "app.exe", false);
            snapshot.files.insert(entry.normalized_path.clone(), entry);
        }
        let registry_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso";
        let registry_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            registry_path,
        );
        snapshot
            .registry
            .insert(registry_entry.id().expect("id"), registry_entry);
        let software_entry = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso",
        );
        snapshot
            .registry
            .insert(software_entry.id().expect("id"), software_entry);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let name_session =
            scan_leftovers_by_target_with("Contoso", &locations, &snapshotter).expect("name scan");
        assert_eq!(name_session.preview().app_id, "scan:contoso");
        assert_eq!(name_session.preview().items.len(), 4);
        assert_eq!(name_session.summary().total_safe, 0);
        assert_eq!(name_session.summary().total_review, 4);
        assert_eq!(name_session.summary().selected_count, 0);
        assert!(name_session.preview().items.iter().any(|item| {
            matches!(
                &item.target,
                LeftoverTarget::RegistryKey(key) if key.path == r"Software\Contoso"
            ) && item.classification == LeftoverClass::NeedsReview
        }));

        let id_session =
            scan_leftovers_by_target_with("registry:hkcu:64:Contoso", &locations, &snapshotter)
                .expect("registry scan");
        assert_eq!(id_session.preview().app_id, "registry:hkcu:64:Contoso");
        assert_eq!(id_session.preview().items.len(), 3);
        assert_eq!(id_session.summary().total_safe, 1);
        assert_eq!(id_session.summary().total_review, 2);
        assert_eq!(id_session.summary().selected_count, 1);
    }

    #[test]
    fn rejects_non_folder_name_targets_without_snapshotting() {
        let locations = locations();
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());

        for target in ["..", "Contoso/Sub", "   ", "Windows"] {
            let session = scan_leftovers_by_target_with(target, &locations, &snapshotter)
                .expect("empty scan");
            assert!(session.preview().is_empty());
        }
        assert!(snapshotter.plans.lock().is_empty());
    }

    #[test]
    fn refreshed_scan_preserves_choices_for_items_that_still_exist() {
        fn item(path: &str, class: LeftoverClass) -> ClassifiedLeftover {
            let (ownership, reason, source) = match class {
                LeftoverClass::SafeToClean => (
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverReason::RegisteredInstallLocation,
                    LeftoverSource::InstallLocation,
                ),
                LeftoverClass::NeedsReview => (
                    OwnershipEvidence::NameMatch,
                    LeftoverReason::NameMatchRequiresReview,
                    LeftoverSource::ApplicationData,
                ),
                LeftoverClass::Protected => (
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverReason::ReparsePoint,
                    LeftoverSource::InstallLocation,
                ),
            };
            ClassifiedLeftover {
                candidate: LeftoverCandidate {
                    target: LeftoverTarget::FileSystem(PathBuf::from(path)),
                    source,
                    ownership,
                    path_facts: Some(PathFacts::default()),
                },
                classification: class,
                reason,
                observed_size_bytes: Some(1024),
            }
        }
        fn session(items: Vec<ClassifiedLeftover>) -> LeftoverPreviewSession {
            LeftoverPreviewSession::from_report(&LeftoverReport {
                app_id: "contoso".to_string(),
                app_name: "Contoso".to_string(),
                items,
                diff: None,
            })
        }
        fn key(path: &str) -> String {
            LeftoverTarget::FileSystem(PathBuf::from(path)).sort_key()
        }
        let keep = r"C:\Program Files\Contoso\keep";
        let cleared = r"C:\Program Files\Contoso\cleared";
        let review = r"C:\Users\Contoso\AppData\Local\Contoso";
        let gone_review = r"C:\Users\Contoso\AppData\Roaming\Contoso";
        let new_safe = r"C:\ProgramData\Contoso";
        let protected = r"C:\Program Files\Contoso\link";

        let mut previous = session(vec![
            item(keep, LeftoverClass::SafeToClean),
            item(cleared, LeftoverClass::SafeToClean),
            item(review, LeftoverClass::NeedsReview),
            item(gone_review, LeftoverClass::NeedsReview),
        ]);
        previous
            .set_selected(&key(cleared), false)
            .expect("deselect safe item");
        previous
            .set_selected(&key(review), true)
            .expect("select review item");
        previous
            .set_selected(&key(gone_review), true)
            .expect("select review item");

        let mut refreshed = session(vec![
            item(keep, LeftoverClass::SafeToClean),
            item(cleared, LeftoverClass::SafeToClean),
            item(review, LeftoverClass::NeedsReview),
            item(new_safe, LeftoverClass::SafeToClean),
            item(protected, LeftoverClass::Protected),
        ]);
        refreshed.preserve_selection_from(&previous);

        assert!(refreshed.selection().is_selected(&key(keep)));
        assert!(!refreshed.selection().is_selected(&key(cleared)));
        assert!(refreshed.selection().is_selected(&key(review)));
        assert!(refreshed.selection().is_selected(&key(new_safe)));
        assert!(!refreshed.selection().is_selected(&key(protected)));
        assert!(refreshed.preview().item(&key(gone_review)).is_none());
        assert_eq!(refreshed.summary().selected_count, 3);
    }

    struct FakeDiscovery {
        directories: HashMap<PathBuf, Vec<String>>,
        registry_keys: HashMap<String, Vec<String>>,
        candidates: Vec<RegistryScanCandidate>,
        terms: Mutex<Vec<String>>,
        fail: bool,
    }

    impl LeftoverLocationDiscovery for FakeDiscovery {
        fn child_directories(&self, root: &Path) -> Result<Vec<String>, PlatformError> {
            if self.fail {
                return Err(PlatformError::LeftoverDiscoveryIo);
            }
            Ok(self.directories.get(root).cloned().unwrap_or_default())
        }

        fn registry_subkey_names(
            &self,
            key: &RegistryKeyRef,
        ) -> Result<Vec<String>, PlatformError> {
            if self.fail {
                return Err(PlatformError::LeftoverDiscoveryIo);
            }
            Ok(self
                .registry_keys
                .get(&key.key_id().unwrap_or_default())
                .cloned()
                .unwrap_or_default())
        }

        fn registry_candidates(
            &self,
            terms: &[String],
        ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
            if self.fail {
                return Err(PlatformError::LeftoverDiscoveryIo);
            }
            *self.terms.lock() = terms.to_vec();
            Ok(self.candidates.clone())
        }
    }

    #[test]
    fn global_scan_finds_orphan_names_and_excludes_installed_and_system_folders() {
        let locations = locations();
        let mut installed = app();
        installed.name = "Contoso Editor".to_string();
        installed.publisher = Some("Contoso Labs".to_string());
        installed.install_location = Some(PathBuf::from(r"C:\Program Files\Contoso"));
        let mut reader = app();
        reader.name = "Fabrikam Reader".to_string();
        reader.publisher = Some("Fabrikam".to_string());
        reader.install_location = None;
        reader.source = AppSource::Msi {
            product_code: "{11111111-2222-3333-4444-555555555555}".to_string(),
        };
        let discovery = FakeDiscovery {
            directories: HashMap::from([
                (
                    PathBuf::from(r"C:\Program Files"),
                    vec![
                        "Contoso".to_string(),
                        "Fabrikam".to_string(),
                        "OldApp".to_string(),
                        "Common Files".to_string(),
                    ],
                ),
                (
                    PathBuf::from(r"C:\Program Files (x86)"),
                    vec!["OldApp".to_string()],
                ),
                (
                    PathBuf::from(r"C:\Users\Contoso\AppData\Local\Programs"),
                    vec!["oldapp".to_string()],
                ),
                (
                    PathBuf::from(r"C:\Users\Contoso\AppData\Local"),
                    vec![
                        "OldApp".to_string(),
                        "Microsoft".to_string(),
                        "Packages".to_string(),
                        "Temp".to_string(),
                        "unis".to_string(),
                    ],
                ),
                (
                    PathBuf::from(r"C:\Users\Contoso\AppData\Roaming"),
                    vec!["OldApp".to_string(), "Microsoft".to_string()],
                ),
                (
                    PathBuf::from(r"C:\ProgramData"),
                    vec![
                        "OldApp".to_string(),
                        "Package Cache".to_string(),
                        "Microsoft".to_string(),
                    ],
                ),
            ]),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let mut snapshot = UninstallSnapshot::default();
        for path in [
            r"C:\Program Files\OldApp",
            r"C:\Program Files (x86)\OldApp",
            r"C:\Users\Contoso\AppData\Local\Programs\OldApp",
            r"C:\Users\Contoso\AppData\Local\OldApp",
            r"C:\Users\Contoso\AppData\Roaming\OldApp",
            r"C:\ProgramData\OldApp",
        ] {
            let item = entry(path, "root", false);
            snapshot.files.insert(item.normalized_path.clone(), item);
        }
        let software_key = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\OldApp",
        );
        snapshot
            .registry
            .insert(software_key.id().expect("id"), software_key);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let session =
            scan_global_leftovers_with(&[installed, reader], &locations, &discovery, &snapshotter)
                .expect("global scan");

        assert_eq!(session.preview().app_id, GLOBAL_SCAN_APP_ID);
        assert_eq!(session.preview().app_name, GLOBAL_SCAN_APP_NAME);
        assert_eq!(session.summary().selected_count, 0);
        assert_eq!(session.preview().counts().safe_to_clean, 0);
        assert_eq!(session.preview().counts().needs_review, 7);
        let targets: Vec<_> = session
            .preview()
            .items
            .iter()
            .map(|item| item.target.clone())
            .collect();
        for path in [
            r"C:\Program Files\OldApp",
            r"C:\Program Files (x86)\OldApp",
            r"C:\Users\Contoso\AppData\Local\Programs\OldApp",
            r"C:\Users\Contoso\AppData\Local\OldApp",
            r"C:\Users\Contoso\AppData\Roaming\OldApp",
            r"C:\ProgramData\OldApp",
        ] {
            assert!(targets.contains(&LeftoverTarget::FileSystem(PathBuf::from(path))));
        }
        assert!(targets.iter().any(|target| {
            matches!(target, LeftoverTarget::RegistryKey(key) if key.path == r"Software\OldApp")
        }));
        assert!(!targets.iter().any(|target| {
            matches!(
                target,
                LeftoverTarget::FileSystem(path)
                    if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                        matches!(
                            name,
                            "Contoso"
                                | "Fabrikam"
                                | "Microsoft"
                                | "Packages"
                                | "Temp"
                                | "Common Files"
                                | "Package Cache"
                                | "unis"
                        )
                    })
            )
        }));
        let plan = &snapshotter.plans.lock()[0];
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\Program Files\OldApp"))
        );
        assert!(
            plan.paths
                .iter()
                .all(|root| !root.path.ends_with("Contoso") && !root.path.ends_with("Fabrikam"))
        );
    }

    #[test]
    fn global_scan_covers_services_startup_associations_com_tasks_and_uninstall_keys() {
        let locations = locations();
        let uninstall_root = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            UNINSTALL_REGISTRY_PATH,
        );
        let discovery = FakeDiscovery {
            directories: HashMap::from([(
                PathBuf::from(r"C:\Program Files"),
                vec!["OldApp".to_string()],
            )]),
            registry_keys: HashMap::from([(
                uninstall_root.key_id().expect("key id"),
                vec!["LegacyTool".to_string(), "Contoso".to_string()],
            )]),
            candidates: vec![
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::LocalMachine,
                        RegistryView::Registry64,
                        r"SYSTEM\CurrentControlSet\Services\OldAppService",
                    ),
                    value_name: None,
                },
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
                    ),
                    value_name: None,
                },
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::LocalMachine,
                        RegistryView::Registry64,
                        r"Software\Classes\OldApp.Document",
                    ),
                    value_name: None,
                },
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        r"Software\Microsoft\Windows\CurrentVersion\Run",
                    ),
                    value_name: Some("OldAppAgent".to_string()),
                },
            ],
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let mut snapshot = UninstallSnapshot::default();
        let task_path = r"C:\Windows\System32\Tasks\OldApp";
        let task = entry(task_path, "task", false);
        snapshot.files.insert(task.normalized_path.clone(), task);
        for (hive, view, path) in [
            (
                RegistryHive::LocalMachine,
                RegistryView::Registry64,
                r"SYSTEM\CurrentControlSet\Services\OldAppService",
            ),
            (
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
            ),
            (
                RegistryHive::LocalMachine,
                RegistryView::Registry64,
                r"Software\Classes\OldApp.Document",
            ),
            (
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LegacyTool",
            ),
        ] {
            let key = RegistrySnapshotEntry::key(hive, view, path);
            snapshot.registry.insert(key.id().expect("key id"), key);
        }
        let run_path = r"Software\Microsoft\Windows\CurrentVersion\Run";
        let run_key = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            run_path,
        );
        snapshot
            .registry
            .insert(run_key.id().expect("run key id"), run_key);
        let run_value = RegistrySnapshotEntry::value(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            run_path,
            "OldAppAgent",
            1,
            vec![0, 0],
        );
        snapshot
            .registry
            .insert(run_value.id().expect("run value id"), run_value);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let session = scan_global_leftovers_with(&[app()], &locations, &discovery, &snapshotter)
            .expect("global scan");

        assert_eq!(session.preview().counts().safe_to_clean, 0);
        assert_eq!(session.preview().counts().needs_review, 6);
        assert_eq!(session.summary().selected_count, 0);
        let sources: Vec<_> = session
            .preview()
            .items
            .iter()
            .map(|item| item.source)
            .collect();
        for source in [
            LeftoverSource::UninstallRegistryKey,
            LeftoverSource::Service,
            LeftoverSource::StartupEntry,
            LeftoverSource::FileAssociation,
            LeftoverSource::ComRegistryKey,
            LeftoverSource::ScheduledTask,
        ] {
            assert!(sources.contains(&source), "missing {source:?}: {sources:?}");
        }
        assert!(session.preview().items.iter().all(|item| {
            item.classification == LeftoverClass::NeedsReview
                && item.ownership == OwnershipEvidence::NameMatch
        }));
        let terms = discovery.terms.lock().clone();
        assert!(terms.contains(&"oldapp".to_string()));
        assert!(terms.contains(&"legacytool".to_string()));
        assert!(
            terms
                .iter()
                .any(|term| term.contains(r"c:\program files\oldapp"))
        );
        assert!(!terms.contains(&"contoso".to_string()));
    }

    #[test]
    fn manual_name_scan_uses_registry_discovery_for_other_leftover_types() {
        let locations = locations();
        let discovery = FakeDiscovery {
            directories: HashMap::new(),
            registry_keys: HashMap::new(),
            candidates: vec![
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::LocalMachine,
                        RegistryView::Registry64,
                        r"SYSTEM\CurrentControlSet\Services\OldAppService",
                    ),
                    value_name: None,
                },
                RegistryScanCandidate {
                    key: RegistryKeyRef::new(
                        RegistryHive::CurrentUser,
                        RegistryView::Registry64,
                        r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
                    ),
                    value_name: None,
                },
            ],
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let mut snapshot = UninstallSnapshot::default();
        for (hive, view, path) in [
            (
                RegistryHive::LocalMachine,
                RegistryView::Registry64,
                r"SYSTEM\CurrentControlSet\Services\OldAppService",
            ),
            (
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Classes\CLSID\{01234567-0000-0000-0000-000000000000}",
            ),
        ] {
            let key = RegistrySnapshotEntry::key(hive, view, path);
            snapshot.registry.insert(key.id().expect("key id"), key);
        }
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let session =
            scan_leftovers_by_target_with_discovery("OldApp", &locations, &discovery, &snapshotter)
                .expect("manual scan");

        assert_eq!(session.preview().counts().needs_review, 2);
        assert_eq!(session.summary().selected_count, 0);
        assert!(
            session
                .preview()
                .items
                .iter()
                .any(|item| item.source == LeftoverSource::Service)
        );
        assert!(
            session
                .preview()
                .items
                .iter()
                .any(|item| item.source == LeftoverSource::ComRegistryKey)
        );
        assert!(discovery.terms.lock().contains(&"oldapp".to_string()));
    }

    #[test]
    fn global_scan_with_only_installed_apps_skips_snapshot_capture() {
        let discovery = FakeDiscovery {
            directories: HashMap::from([(
                PathBuf::from(r"C:\Program Files"),
                vec!["Contoso".to_string(), "Microsoft".to_string()],
            )]),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let snapshotter = FakeSnapshotter::failing(PlatformError::SnapshotTooLarge);

        let session = scan_global_leftovers_with(&[app()], &locations(), &discovery, &snapshotter)
            .expect("empty global scan");

        assert!(session.preview().is_empty());
        assert!(snapshotter.plans.lock().is_empty());
    }

    #[test]
    fn global_scan_propagates_discovery_failure() {
        let discovery = FakeDiscovery {
            directories: HashMap::new(),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: true,
        };
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());

        let error = scan_global_leftovers_with(&[], &locations(), &discovery, &snapshotter)
            .expect_err("discovery error");

        assert!(matches!(
            error,
            AppError::Platform(PlatformError::LeftoverDiscoveryIo)
        ));
    }
}
