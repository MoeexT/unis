//! Application-level snapshot capture and leftover evaluation.

use std::fmt;

use unis_core::{
    AppScanIdentity, GLOBAL_SCAN_APP_ID, GLOBAL_SCAN_APP_NAME, InstalledApp, LeftoverCandidate,
    LeftoverPreview, LeftoverReport, LeftoverSelection, LeftoverSelectionError,
    LeftoverSelectionSummary, LeftoverSource, LeftoverTarget, OwnerObservation, OwnershipEvidence,
    RegistryHive, RegistryKeyRef, RegistryView, SnapshotDiff, SnapshotPlan, SystemLocations,
    UNINSTALL_REGISTRY_PATH, UninstallSnapshot, build_global_scan_plan, build_name_scan_plan,
    build_observation_scan_plan, build_registry_scan_plan, build_snapshot_plan,
    build_verification_plan, evaluate_leftover_plan, evaluate_leftover_snapshots,
    extend_plan_with_discovered_paths, extend_plan_with_discovered_registry,
    extend_plan_with_discovered_registry_checked, extend_plan_with_discovered_shortcuts,
    extend_plan_with_discovered_software_keys, extend_plan_with_discovered_tasks,
    extract_app_scan_identity, extract_name_scan_identity, extract_observation_scan_identity,
    global_scan_roots, is_filesystem_container_ignored, is_protected_microsoft_software_child,
    is_software_container_ignored, is_system_host_observation, matches_product_name,
    matches_vendor_name, parse_registry_app_id, scan_global_search_terms, scan_search_terms,
    scan_search_terms_for_identity, scheduled_tasks_root, select_global_scan_names,
    shortcut_discovery_roots, targeted_discovery_roots,
};
use unis_platform::{
    LeftoverDiscoveryObserver, LeftoverLocationDiscovery, PlatformError, RegistryDiscoveryProgress,
    SnapshotObserver, SnapshotPhase, SnapshotProgress, SnapshotSource,
    WindowsLeftoverLocationDiscovery, WindowsSnapshotSource, current_system_locations,
};

use crate::AppError;

/// Stage reported while a leftover scan runs off the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftoverScanPhase {
    Discovering,
    SearchingRegistry,
    ScanningFiles,
    ScanningRegistry,
    Evaluating,
}

impl fmt::Display for LeftoverScanPhase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Discovering => "discovery",
            Self::SearchingRegistry => "registry matching",
            Self::ScanningFiles => "file scanning",
            Self::ScanningRegistry => "registry scanning",
            Self::Evaluating => "result evaluation",
        };
        formatter.write_str(label)
    }
}

/// Progress reported while a leftover scan runs off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftoverScanProgress {
    pub phase: LeftoverScanPhase,
    pub phase_index: usize,
    pub phase_count: usize,
    pub completed_units: usize,
    pub total_units: usize,
    pub entries_examined: usize,
    pub candidates_found: usize,
    pub current_location: Option<String>,
}

impl Default for LeftoverScanProgress {
    fn default() -> Self {
        Self {
            phase: LeftoverScanPhase::Discovering,
            phase_index: 0,
            phase_count: 1,
            completed_units: 0,
            total_units: 0,
            entries_examined: 0,
            candidates_found: 0,
            current_location: None,
        }
    }
}

/// Observer polled and notified while a leftover scan runs.
pub trait LeftoverScanObserver {
    fn progress(&mut self, _progress: LeftoverScanProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by callers that do not need progress or cancellation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopLeftoverScanObserver;

impl LeftoverScanObserver for NoopLeftoverScanObserver {}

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

    /// Return a session without the removed targets, preserving choices for the rest.
    pub fn without_targets(&self, removed_keys: &std::collections::BTreeSet<String>) -> Self {
        let retained: std::collections::BTreeSet<String> = self
            .preview
            .items
            .iter()
            .map(|item| item.key())
            .filter(|key| !removed_keys.contains(key))
            .collect();
        let preview = self.preview.retain_keys(&retained);
        let mut selection = LeftoverSelection::for_preview(&preview);
        selection.preserve_from(&preview, &self.preview, &self.selection);
        Self {
            preview,
            selection,
            diff: self.diff.clone(),
        }
    }

    /// Re-apply the user's choices to a refreshed scan. Items that are gone keep
    /// nothing selected; items new to the refreshed scan keep their defaults.
    pub fn preserve_selection_from(&mut self, previous: &Self) {
        self.selection
            .preserve_from(&self.preview, &previous.preview, &previous.selection);
    }

    /// Replace only the verified subset of items with fresh observations while
    /// keeping unverified items untouched and preserving explicit user choices.
    pub fn with_verified_selection(
        &self,
        verified_keys: &std::collections::BTreeSet<String>,
        verified_report: &LeftoverReport,
    ) -> Self {
        let preview = self
            .preview
            .apply_verified_subset(verified_keys, verified_report);
        let mut selection = LeftoverSelection::for_preview(&preview);
        selection.preserve_from(&preview, &self.preview, &self.selection);
        Self {
            preview,
            selection,
            diff: self.diff.clone(),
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

const MAX_VENDOR_FS_CONTAINERS_PER_ROOT: usize = 32;
const MAX_FALLBACK_FS_CONTAINERS_PER_ROOT: usize = 512;
const MAX_VENDOR_SOFTWARE_KEYS_PER_VIEW: usize = 32;
const MAX_FALLBACK_SOFTWARE_KEYS_PER_VIEW: usize = 512;

const SOFTWARE_DISCOVERY_VIEWS: [(RegistryHive, RegistryView); 3] = [
    (RegistryHive::CurrentUser, RegistryView::Registry64),
    (RegistryHive::LocalMachine, RegistryView::Registry64),
    (RegistryHive::LocalMachine, RegistryView::Registry32),
];

fn extend_plan_with_registry_discovery(
    plan: &mut SnapshotPlan,
    identity: &AppScanIdentity,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
) -> Result<(), AppError> {
    let terms = scan_search_terms_for_identity(identity, plan);
    if terms.is_empty() {
        return Ok(());
    }
    let candidates = discovery.registry_candidates(&terms)?;
    extend_plan_with_discovered_registry(plan, &candidates, OwnershipEvidence::NameMatch);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn discover_targeted_locations_observed(
    plan: &mut SnapshotPlan,
    identity: &AppScanIdentity,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    reporter: &mut ScanReporter<'_>,
    phase_index: usize,
    phase_count: usize,
    allow_verified_associations: bool,
) -> Result<(), AppError> {
    let fs_roots = targeted_discovery_roots(locations);
    let shortcut_roots = shortcut_discovery_roots(locations);
    let tasks_root = scheduled_tasks_root(locations);
    let total_units = fs_roots.len()
        + SOFTWARE_DISCOVERY_VIEWS.len()
        + shortcut_roots.len()
        + usize::from(tasks_root.is_some());
    reporter.begin_phase(
        LeftoverScanPhase::Discovering,
        phase_index,
        phase_count,
        total_units,
        None,
    )?;
    if identity.product_names.is_empty() && identity.anchor_paths.is_empty() {
        reporter.complete_phase();
        return reporter.check_cancel();
    }

    let mut matched_paths: Vec<(std::path::PathBuf, LeftoverSource)> = Vec::new();
    let mut vendor_fs_containers: Vec<(std::path::PathBuf, LeftoverSource)> = Vec::new();
    let mut fallback_fs_containers: Vec<(std::path::PathBuf, LeftoverSource)> = Vec::new();

    for (root, source) in fs_roots {
        reporter.set_location(Some(root.to_string_lossy().into_owned()))?;
        let current_phase = reporter.phase;
        let children = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .child_directories_observed(&root, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        let mut root_vendor_count = 0usize;
        let mut root_fallback_count = 0usize;
        for child in children {
            reporter.check_cancel()?;
            if matches_product_name(&child, identity, false) {
                matched_paths.push((root.join(&child), source));
            } else if matches_vendor_name(&child, identity)
                && !is_filesystem_container_ignored(&child, identity)
            {
                if root_vendor_count < MAX_VENDOR_FS_CONTAINERS_PER_ROOT {
                    root_vendor_count += 1;
                    vendor_fs_containers.push((root.join(&child), source));
                }
            } else if !is_filesystem_container_ignored(&child, identity)
                && root_fallback_count < MAX_FALLBACK_FS_CONTAINERS_PER_ROOT
            {
                root_fallback_count += 1;
                fallback_fs_containers.push((root.join(&child), source));
            }
        }
        reporter.advance(1)?;
    }

    for (container, source, is_vendor) in vendor_fs_containers
        .into_iter()
        .map(|(path, source)| (path, source, true))
        .chain(
            fallback_fs_containers
                .into_iter()
                .map(|(path, source)| (path, source, false)),
        )
    {
        reporter.check_cancel()?;
        let current_phase = reporter.phase;
        let grandchildren = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .child_directories_observed(&container, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        for grandchild in grandchildren {
            reporter.check_cancel()?;
            if matches_product_name(&grandchild, identity, is_vendor) {
                matched_paths.push((container.join(&grandchild), source));
            }
        }
    }

    extend_plan_with_discovered_paths(
        plan,
        &matched_paths,
        OwnershipEvidence::NameMatch,
        locations,
    );

    let mut matched_keys: Vec<RegistryKeyRef> = Vec::new();
    let mut vendor_sw_keys: Vec<(RegistryHive, RegistryView, String)> = Vec::new();
    let mut fallback_sw_keys: Vec<(RegistryHive, RegistryView, String)> = Vec::new();

    for (hive, view) in SOFTWARE_DISCOVERY_VIEWS {
        let software_root = RegistryKeyRef::new(hive, view, "Software");
        reporter.set_location(Some(software_root.path.clone()))?;
        let current_phase = reporter.phase;
        let subkeys = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .registry_subkey_names_observed(&software_root, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        let mut view_vendor_count = 0usize;
        let mut view_fallback_count = 0usize;
        for subkey in subkeys {
            reporter.check_cancel()?;
            if is_software_container_ignored(&subkey, identity) {
                continue;
            }
            if matches_product_name(&subkey, identity, false) {
                matched_keys.push(RegistryKeyRef::new(
                    hive,
                    view,
                    format!(r"Software\{subkey}"),
                ));
            } else if matches_vendor_name(&subkey, identity) {
                if view_vendor_count < MAX_VENDOR_SOFTWARE_KEYS_PER_VIEW {
                    view_vendor_count += 1;
                    vendor_sw_keys.push((hive, view, subkey));
                }
            } else if view_fallback_count < MAX_FALLBACK_SOFTWARE_KEYS_PER_VIEW {
                view_fallback_count += 1;
                fallback_sw_keys.push((hive, view, subkey));
            }
        }
        reporter.advance(1)?;
    }

    for (hive, view, container_name, is_vendor) in vendor_sw_keys
        .into_iter()
        .map(|(h, v, n)| (h, v, n, true))
        .chain(
            fallback_sw_keys
                .into_iter()
                .map(|(h, v, n)| (h, v, n, false)),
        )
    {
        reporter.check_cancel()?;
        let container_key = RegistryKeyRef::new(hive, view, format!(r"Software\{container_name}"));
        let current_phase = reporter.phase;
        let children = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .registry_subkey_names_observed(&container_key, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        let is_microsoft = container_name.eq_ignore_ascii_case("microsoft");
        for child in children {
            reporter.check_cancel()?;
            if is_microsoft && is_protected_microsoft_software_child(&child) {
                continue;
            }
            if matches_product_name(&child, identity, is_vendor) {
                matched_keys.push(RegistryKeyRef::new(
                    hive,
                    view,
                    format!(r"Software\{container_name}\{child}"),
                ));
            }
        }
    }

    extend_plan_with_discovered_software_keys(plan, &matched_keys, OwnershipEvidence::NameMatch);

    let before_p1_paths = plan.paths.len();
    for root in shortcut_roots {
        reporter.set_location(Some(root.to_string_lossy().into_owned()))?;
        let current_phase = reporter.phase;
        let shortcuts = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .shortcuts_observed(&root, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        extend_plan_with_discovered_shortcuts(
            plan,
            &shortcuts,
            identity,
            allow_verified_associations,
            locations,
        );
        reporter.advance(1)?;
    }

    if let Some(tasks_root) = tasks_root {
        reporter.set_location(Some(tasks_root.to_string_lossy().into_owned()))?;
        let current_phase = reporter.phase;
        let tasks = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index,
                phase_count,
                candidates_found: reporter.candidates_found,
            };
            discovery
                .scheduled_tasks_observed(&tasks_root, &mut adapter)
                .map_err(|error| map_scan_platform_error(error, current_phase))?
        };
        extend_plan_with_discovered_tasks(
            plan,
            &tasks,
            identity,
            allow_verified_associations,
            locations,
        );
        reporter.advance(1)?;
    }

    let added_p1 = plan.paths.len().saturating_sub(before_p1_paths);
    reporter.candidates_found = reporter
        .candidates_found
        .saturating_add(matched_paths.len())
        .saturating_add(matched_keys.len())
        .saturating_add(added_p1);
    reporter.complete_phase();
    reporter.check_cancel()
}

fn map_scan_platform_error(error: PlatformError, phase: LeftoverScanPhase) -> AppError {
    match error {
        PlatformError::ScanCancelled => AppError::ScanCancelled { phase },
        other => AppError::Platform(other),
    }
}

fn snapshot_scan_phase(phase: SnapshotPhase) -> LeftoverScanPhase {
    match phase {
        SnapshotPhase::Filesystem => LeftoverScanPhase::ScanningFiles,
        SnapshotPhase::Registry => LeftoverScanPhase::ScanningRegistry,
    }
}

struct ScanReporter<'a> {
    observer: &'a mut dyn LeftoverScanObserver,
    phase: LeftoverScanPhase,
    phase_index: usize,
    phase_count: usize,
    completed_units: usize,
    total_units: usize,
    entries_examined: usize,
    candidates_found: usize,
    current_location: Option<String>,
}

impl<'a> ScanReporter<'a> {
    fn new(observer: &'a mut dyn LeftoverScanObserver) -> Self {
        Self {
            observer,
            phase: LeftoverScanPhase::Discovering,
            phase_index: 0,
            phase_count: 1,
            completed_units: 0,
            total_units: 0,
            entries_examined: 0,
            candidates_found: 0,
            current_location: None,
        }
    }

    fn check_cancel(&self) -> Result<(), AppError> {
        if self.observer.should_cancel() {
            Err(AppError::ScanCancelled { phase: self.phase })
        } else {
            Ok(())
        }
    }

    fn emit(&mut self) {
        self.observer.progress(LeftoverScanProgress {
            phase: self.phase,
            phase_index: self.phase_index,
            phase_count: self.phase_count,
            completed_units: self.completed_units,
            total_units: self.total_units,
            entries_examined: self.entries_examined,
            candidates_found: self.candidates_found,
            current_location: self.current_location.clone(),
        });
    }

    fn begin_phase(
        &mut self,
        phase: LeftoverScanPhase,
        phase_index: usize,
        phase_count: usize,
        total_units: usize,
        current_location: Option<String>,
    ) -> Result<(), AppError> {
        self.phase = phase;
        self.phase_index = phase_index;
        self.phase_count = phase_count;
        self.completed_units = 0;
        self.total_units = total_units.max(1);
        self.current_location = current_location;
        self.emit();
        self.check_cancel()
    }

    fn set_location(&mut self, location: Option<String>) -> Result<(), AppError> {
        self.current_location = location;
        self.emit();
        self.check_cancel()
    }

    fn advance(&mut self, units: usize) -> Result<(), AppError> {
        self.completed_units = self
            .completed_units
            .saturating_add(units)
            .min(self.total_units);
        self.emit();
        self.check_cancel()
    }

    fn complete_phase(&mut self) {
        self.completed_units = self.total_units.max(1);
        self.total_units = self.total_units.max(1);
        self.emit();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegistrySearchScope {
    ExactName,
    Global,
}

struct DiscoveryObserverAdapter<'a> {
    observer: &'a mut dyn LeftoverScanObserver,
    phase_index: usize,
    phase_count: usize,
    candidates_found: usize,
}

impl LeftoverDiscoveryObserver for DiscoveryObserverAdapter<'_> {
    fn registry_progress(&mut self, progress: RegistryDiscoveryProgress) {
        self.candidates_found = self.candidates_found.max(progress.candidates_found);
        self.observer.progress(LeftoverScanProgress {
            phase: LeftoverScanPhase::SearchingRegistry,
            phase_index: self.phase_index,
            phase_count: self.phase_count,
            completed_units: progress.completed_sections,
            total_units: progress.total_sections.max(1),
            entries_examined: 0,
            candidates_found: self.candidates_found,
            current_location: None,
        });
    }

    fn should_cancel(&self) -> bool {
        self.observer.should_cancel()
    }
}

struct SnapshotObserverAdapter<'a> {
    observer: &'a mut dyn LeftoverScanObserver,
    phase_index: usize,
    phase_count: usize,
    candidates_found: usize,
    phase: SnapshotPhase,
    file_entries: usize,
    registry_entries: usize,
}

impl SnapshotObserver for SnapshotObserverAdapter<'_> {
    fn progress(&mut self, progress: SnapshotProgress) {
        self.phase = progress.phase;
        self.file_entries = progress.file_entries;
        self.registry_entries = progress.registry_entries;
        self.observer.progress(LeftoverScanProgress {
            phase: snapshot_scan_phase(progress.phase),
            phase_index: self.phase_index,
            phase_count: self.phase_count,
            completed_units: progress.completed_roots,
            total_units: progress.total_roots.max(1),
            entries_examined: progress
                .file_entries
                .saturating_add(progress.registry_entries),
            candidates_found: self.candidates_found,
            current_location: progress.current_location,
        });
    }

    fn should_cancel(&self) -> bool {
        self.observer.should_cancel()
    }
}

fn extend_plan_with_registry_discovery_observed(
    plan: &mut SnapshotPlan,
    names: &[String],
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    reporter: &mut ScanReporter<'_>,
    phase_index: usize,
    phase_count: usize,
    scope: RegistrySearchScope,
) -> Result<(), AppError> {
    let terms = match scope {
        RegistrySearchScope::ExactName => scan_search_terms(names, plan),
        RegistrySearchScope::Global => scan_global_search_terms(names),
    };
    let total_sections = if terms.is_empty() { 1 } else { 6 };
    reporter.begin_phase(
        LeftoverScanPhase::SearchingRegistry,
        phase_index,
        phase_count,
        total_sections,
        None,
    )?;
    if terms.is_empty() {
        reporter.complete_phase();
        return reporter.check_cancel();
    }
    let current_phase = reporter.phase;
    let (result, observed_candidates) = {
        let mut adapter = DiscoveryObserverAdapter {
            observer: &mut *reporter.observer,
            phase_index,
            phase_count,
            candidates_found: reporter.candidates_found,
        };
        let result = discovery.registry_candidates_observed(&terms, &mut adapter);
        (result, adapter.candidates_found)
    };
    match result {
        Ok(candidates) => {
            reporter.candidates_found = observed_candidates.max(candidates.len());
            reporter.check_cancel()?;
            extend_plan_with_discovered_registry_checked(
                plan,
                &candidates,
                OwnershipEvidence::NameMatch,
                |_, _| reporter.check_cancel(),
            )?;
            reporter.complete_phase();
            reporter.check_cancel()
        }
        Err(error) => Err(map_scan_platform_error(error, current_phase)),
    }
}

fn capture_plan_observed(
    plan: &SnapshotPlan,
    snapshotter: &(impl SnapshotSource + ?Sized),
    reporter: &mut ScanReporter<'_>,
    phase_index: usize,
    phase_count: usize,
) -> Result<UninstallSnapshot, AppError> {
    let total_roots = plan.paths.len() + plan.registry.len() + plan.registry_values.len();
    reporter.begin_phase(
        LeftoverScanPhase::ScanningFiles,
        phase_index,
        phase_count,
        total_roots,
        None,
    )?;
    if total_roots == 0 {
        reporter.complete_phase();
        reporter.check_cancel()?;
        return Ok(UninstallSnapshot::default());
    }
    let candidates_found = reporter.candidates_found;
    let (result, phase, file_entries, registry_entries) = {
        let mut adapter = SnapshotObserverAdapter {
            observer: &mut *reporter.observer,
            phase_index,
            phase_count,
            candidates_found,
            phase: SnapshotPhase::Filesystem,
            file_entries: 0,
            registry_entries: 0,
        };
        let result = snapshotter.capture_observed(plan, &mut adapter);
        (
            result,
            adapter.phase,
            adapter.file_entries,
            adapter.registry_entries,
        )
    };
    reporter.phase = snapshot_scan_phase(phase);
    reporter.entries_examined = file_entries.saturating_add(registry_entries);
    match result {
        Ok(snapshot) => {
            reporter.complete_phase();
            reporter.check_cancel()?;
            Ok(snapshot)
        }
        Err(error) => Err(map_scan_platform_error(error, reporter.phase)),
    }
}

fn evaluate_observed<T>(
    reporter: &mut ScanReporter<'_>,
    phase_index: usize,
    phase_count: usize,
    evaluate: impl FnOnce() -> T,
) -> Result<T, AppError> {
    reporter.begin_phase(
        LeftoverScanPhase::Evaluating,
        phase_index,
        phase_count,
        1,
        None,
    )?;
    reporter.check_cancel()?;
    let value = evaluate();
    reporter.complete_phase();
    reporter.check_cancel()?;
    Ok(value)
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
    let identity = extract_app_scan_identity(app, locations);
    let mut plan = build_snapshot_plan(app, locations);
    let mut noop = NoopLeftoverScanObserver;
    let mut reporter = ScanReporter::new(&mut noop);
    discover_targeted_locations_observed(
        &mut plan,
        &identity,
        locations,
        discovery,
        &mut reporter,
        0,
        2,
        true,
    )?;
    extend_plan_with_registry_discovery(&mut plan, &identity, discovery)?;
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
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_observed(app, &mut observer)
}

/// Scan an installed application while reporting progress and honouring cancellation.
pub fn scan_leftovers_observed(
    app: &InstalledApp,
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_observed_with(
        app,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
        observer,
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
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_observed_with(app, locations, discovery, snapshotter, &mut observer)
}

/// Scan an installed application with injected leftovers discovery while
/// reporting progress and honouring cancellation.
pub fn scan_leftovers_observed_with(
    app: &InstalledApp,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let mut reporter = ScanReporter::new(observer);
    let identity = extract_app_scan_identity(app, locations);
    let mut plan = build_snapshot_plan(app, locations);
    discover_targeted_locations_observed(
        &mut plan,
        &identity,
        locations,
        discovery,
        &mut reporter,
        0,
        4,
        true,
    )?;
    extend_plan_with_registry_discovery_observed(
        &mut plan,
        &identity.product_names,
        discovery,
        &mut reporter,
        1,
        4,
        RegistrySearchScope::ExactName,
    )?;
    let snapshot = capture_plan_observed(&plan, snapshotter, &mut reporter, 2, 4)?;
    let report = evaluate_observed(&mut reporter, 3, 4, || {
        evaluate_leftover_plan(&app.id, &app.name, &plan, locations, None, &snapshot, &[])
    })?;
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
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_after_uninstall_observed(app, before, &mut observer)
}

/// Scan leftovers after an uninstall while reporting progress and honouring
/// cancellation.
pub fn scan_leftovers_after_uninstall_observed(
    app: &InstalledApp,
    before: Option<&LeftoverSnapshotSession>,
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_after_uninstall_observed_with(
        app,
        before,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
        observer,
    )
}

/// Scan leftovers after an uninstall with injected collaborators while
/// reporting progress and honouring cancellation.
pub fn scan_leftovers_after_uninstall_observed_with(
    app: &InstalledApp,
    before: Option<&LeftoverSnapshotSession>,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let Some(before) = before else {
        return scan_leftovers_observed_with(app, locations, discovery, snapshotter, observer);
    };
    let mut reporter = ScanReporter::new(observer);
    let identity = extract_app_scan_identity(app, locations);
    let mut after_plan = before.plan.clone();
    discover_targeted_locations_observed(
        &mut after_plan,
        &identity,
        locations,
        discovery,
        &mut reporter,
        0,
        4,
        true,
    )?;
    extend_plan_with_registry_discovery_observed(
        &mut after_plan,
        &identity.product_names,
        discovery,
        &mut reporter,
        1,
        4,
        RegistrySearchScope::ExactName,
    )?;
    let after = capture_plan_observed(&after_plan, snapshotter, &mut reporter, 2, 4)?;
    let report = evaluate_observed(&mut reporter, 3, 4, || {
        evaluate_leftover_snapshots(
            app,
            &after_plan,
            &before.locations,
            Some(&before.snapshot),
            &after,
            &[],
        )
    })?;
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
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_by_target_observed(target, &mut observer)
}

/// Scan a former application target while reporting progress and honouring
/// cancellation.
pub fn scan_leftovers_by_target_observed(
    target: &str,
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_by_target_observed_with(
        target,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
        observer,
    )
}

fn target_scan_plan(target: &str, locations: &SystemLocations) -> (String, String, SnapshotPlan) {
    let trimmed = target.trim();
    if let Some((hive, view, key)) = parse_registry_app_id(trimmed) {
        (
            trimmed.to_string(),
            key.clone(),
            build_registry_scan_plan(hive, view, &key, locations),
        )
    } else {
        (
            format!("scan:{}", trimmed.to_lowercase()),
            trimmed.to_string(),
            build_name_scan_plan(trimmed, locations),
        )
    }
}

/// Scan a former application target using injected locations and snapshotter.
pub fn scan_leftovers_by_target_with(
    target: &str,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
) -> Result<LeftoverPreviewSession, AppError> {
    let (app_id, app_name, plan) = target_scan_plan(target, locations);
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
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_by_target_observed_with(target, locations, discovery, snapshotter, &mut observer)
}

/// Scan a former application target with injected discovery while reporting
/// progress and honouring cancellation.
pub fn scan_leftovers_by_target_observed_with(
    target: &str,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let mut reporter = ScanReporter::new(observer);
    let (app_id, app_name, mut plan) = target_scan_plan(target, locations);
    let identity = extract_name_scan_identity(&app_name);
    discover_targeted_locations_observed(
        &mut plan,
        &identity,
        locations,
        discovery,
        &mut reporter,
        0,
        4,
        false,
    )?;
    extend_plan_with_registry_discovery_observed(
        &mut plan,
        &identity.product_names,
        discovery,
        &mut reporter,
        1,
        4,
        RegistrySearchScope::ExactName,
    )?;
    let snapshot = capture_plan_observed(&plan, snapshotter, &mut reporter, 2, 4)?;
    let report = evaluate_observed(&mut reporter, 3, 4, || {
        evaluate_leftover_plan(&app_id, &app_name, &plan, locations, None, &snapshot, &[])
    })?;
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan allowed install and app data locations on this PC for leftovers of
/// applications that are no longer installed.
pub fn scan_global_leftovers() -> Result<LeftoverPreviewSession, AppError> {
    let mut observer = NoopLeftoverScanObserver;
    scan_global_leftovers_observed(&mut observer)
}

/// Scan allowed install and app data locations on this PC while reporting
/// progress and honouring cancellation.
pub fn scan_global_leftovers_observed(
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let installed = crate::list_installed()?;
    let locations = current_system_locations();
    let history_hints = crate::load_history()
        .map(|history| history.uninstalled_app_name_hints())
        .unwrap_or_default();
    scan_global_leftovers_observed_with_hints(
        &installed,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
        &history_hints,
        observer,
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
    let mut observer = NoopLeftoverScanObserver;
    scan_global_leftovers_observed_with(installed, locations, discovery, snapshotter, &mut observer)
}

/// Run a global leftover scan with injected collaborators while reporting
/// progress and honouring cancellation.
pub fn scan_global_leftovers_observed_with(
    installed: &[InstalledApp],
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    scan_global_leftovers_observed_with_hints(
        installed,
        locations,
        discovery,
        snapshotter,
        &[],
        observer,
    )
}

fn scan_global_leftovers_observed_with_hints(
    installed: &[InstalledApp],
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    history_hints: &[String],
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let mut reporter = ScanReporter::new(observer);
    let roots = global_scan_roots(locations);
    let registry_views = [
        (RegistryHive::LocalMachine, RegistryView::Registry64),
        (RegistryHive::LocalMachine, RegistryView::Registry32),
        (RegistryHive::CurrentUser, RegistryView::Registry64),
    ];
    let total_locations = roots.len() + registry_views.len();
    reporter.begin_phase(LeftoverScanPhase::Discovering, 0, 4, total_locations, None)?;
    let mut discovered = Vec::new();
    for root in roots {
        reporter.set_location(Some(root.to_string_lossy().into_owned()))?;
        let current_phase = reporter.phase;
        let result = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index: 0,
                phase_count: 4,
                candidates_found: 0,
            };
            discovery.child_directories_observed(&root, &mut adapter)
        };
        let directories = result.map_err(|error| map_scan_platform_error(error, current_phase))?;
        discovered.extend(directories);
        reporter.advance(1)?;
    }
    for (hive, view) in registry_views {
        let key = RegistryKeyRef::new(hive, view, UNINSTALL_REGISTRY_PATH);
        reporter.set_location(Some(key.path.clone()))?;
        let current_phase = reporter.phase;
        let result = {
            let mut adapter = DiscoveryObserverAdapter {
                observer: &mut *reporter.observer,
                phase_index: 0,
                phase_count: 4,
                candidates_found: 0,
            };
            discovery.registry_subkey_names_observed(&key, &mut adapter)
        };
        let names = result.map_err(|error| map_scan_platform_error(error, current_phase))?;
        discovered.extend(names);
        reporter.advance(1)?;
    }
    discovered.extend(history_hints.iter().cloned());
    let names = select_global_scan_names(installed, &discovered);
    reporter.candidates_found = names.len();
    reporter.complete_phase();
    reporter.check_cancel()?;
    let mut plan = build_global_scan_plan(installed, &discovered, locations);
    extend_plan_with_registry_discovery_observed(
        &mut plan,
        &names,
        discovery,
        &mut reporter,
        1,
        4,
        RegistrySearchScope::Global,
    )?;
    let snapshot = capture_plan_observed(&plan, snapshotter, &mut reporter, 2, 4)?;
    let report = evaluate_observed(&mut reporter, 3, 4, || {
        evaluate_leftover_plan(
            GLOBAL_SCAN_APP_ID,
            GLOBAL_SCAN_APP_NAME,
            &plan,
            locations,
            None,
            &snapshot,
            &[],
        )
    })?;
    Ok(LeftoverPreviewSession::from_report(&report))
}

/// Scan all associated files, shortcuts, registry entries, startup values,
/// services, and scheduled tasks for a picked window, dropped `.lnk` shortcut,
/// or file/folder path. Every discovered item stays `NeedsReview`.
pub fn scan_leftovers_for_observation_observed(
    observation: &OwnerObservation,
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    scan_leftovers_for_observation_observed_with(
        observation,
        &locations,
        &WindowsLeftoverLocationDiscovery::new(),
        &WindowsSnapshotSource::new(),
        observer,
    )
}

/// Scan all associated items for an observation using injected collaborators.
pub fn scan_leftovers_for_observation_observed_with(
    observation: &OwnerObservation,
    locations: &SystemLocations,
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let identity = extract_observation_scan_identity(observation, locations);
    let (app_id, app_name, mut plan) =
        build_observation_scan_plan(observation, &identity, locations);
    if is_system_host_observation(observation) {
        let report = LeftoverReport {
            app_id,
            app_name,
            items: Vec::new(),
            diff: None,
        };
        return Ok(LeftoverPreviewSession::from_report(&report));
    }
    let mut reporter = ScanReporter::new(observer);
    discover_targeted_locations_observed(
        &mut plan,
        &identity,
        locations,
        discovery,
        &mut reporter,
        0,
        4,
        false,
    )?;
    let mut extra_terms = scan_search_terms_for_identity(&identity, &plan);
    for anchor in &identity.anchor_paths {
        let s = anchor.as_str().trim_end_matches('\\').to_string();
        if s.len() > 3 && !extra_terms.iter().any(|existing| existing == &s) {
            extra_terms.push(s);
        }
    }
    extend_plan_with_registry_terms_observed(
        &mut plan,
        &extra_terms,
        discovery,
        &mut reporter,
        1,
        4,
    )?;
    let snapshot = capture_plan_observed(&plan, snapshotter, &mut reporter, 2, 4)?;
    let report = evaluate_observed(&mut reporter, 3, 4, || {
        evaluate_leftover_plan(&app_id, &app_name, &plan, locations, None, &snapshot, &[])
    })?;
    Ok(LeftoverPreviewSession::from_report(&report))
}

fn extend_plan_with_registry_terms_observed(
    plan: &mut SnapshotPlan,
    terms: &[String],
    discovery: &(impl LeftoverLocationDiscovery + ?Sized),
    reporter: &mut ScanReporter<'_>,
    phase_index: usize,
    phase_count: usize,
) -> Result<(), AppError> {
    let total_sections = if terms.is_empty() { 1 } else { 6 };
    reporter.begin_phase(
        LeftoverScanPhase::SearchingRegistry,
        phase_index,
        phase_count,
        total_sections,
        None,
    )?;
    if terms.is_empty() {
        reporter.complete_phase();
        return reporter.check_cancel();
    }
    let current_phase = reporter.phase;
    let (result, observed_candidates) = {
        let mut adapter = DiscoveryObserverAdapter {
            observer: &mut *reporter.observer,
            phase_index,
            phase_count,
            candidates_found: reporter.candidates_found,
        };
        let result = discovery.registry_candidates_observed(terms, &mut adapter);
        (result, adapter.candidates_found)
    };
    match result {
        Ok(candidates) => {
            reporter.candidates_found = observed_candidates.max(candidates.len());
            reporter.check_cancel()?;
            extend_plan_with_discovered_registry_checked(
                plan,
                &candidates,
                OwnershipEvidence::NameMatch,
                |_, _| reporter.check_cancel(),
            )?;
            reporter.complete_phase();
            reporter.check_cancel()
        }
        Err(error) => Err(map_scan_platform_error(error, current_phase)),
    }
}

/// Observe a `.lnk` shortcut, executable, or folder path and scan all
/// associated items read-only (CLI helper).
pub fn scan_leftovers_for_path(input: &str) -> Result<LeftoverPreviewSession, AppError> {
    let observation = crate::owner::observe_owner_path(input)?;
    let mut observer = NoopLeftoverScanObserver;
    scan_leftovers_for_observation_observed(&observation, &mut observer)
}

/// Quickly verify only the currently selected items in an existing preview
/// session without re-scanning unrelated directories or registry trees.
pub fn verify_selected_leftovers_observed(
    session: &LeftoverPreviewSession,
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let locations = current_system_locations();
    verify_selected_leftovers_observed_with(
        session,
        &locations,
        &WindowsSnapshotSource::new(),
        observer,
    )
}

/// Quickly verify only the currently selected items using injected locations
/// and snapshotter.
pub fn verify_selected_leftovers_observed_with(
    session: &LeftoverPreviewSession,
    locations: &SystemLocations,
    snapshotter: &(impl SnapshotSource + ?Sized),
    observer: &mut dyn LeftoverScanObserver,
) -> Result<LeftoverPreviewSession, AppError> {
    let selected_items: Vec<_> = session
        .selection()
        .selected_items(session.preview())
        .cloned()
        .collect();
    if selected_items.is_empty() {
        return Ok(session.clone());
    }
    let verified_keys: std::collections::BTreeSet<String> = selected_items
        .iter()
        .map(unis_core::LeftoverPreviewItem::key)
        .collect();
    let plan = build_verification_plan(&selected_items);
    let mut reporter = ScanReporter::new(observer);
    let snapshot = capture_plan_observed(&plan, snapshotter, &mut reporter, 0, 2)?;
    let report = evaluate_observed(&mut reporter, 1, 2, || {
        evaluate_leftover_plan(
            &session.preview().app_id,
            &session.preview().app_name,
            &plan,
            locations,
            None,
            &snapshot,
            &[],
        )
    })?;
    Ok(session.with_verified_selection(&verified_keys, &report))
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
    use unis_platform::{
        LeftoverLocationDiscovery, PlatformError, SnapshotObserver, SnapshotPhase,
        SnapshotProgress, SnapshotSource,
    };

    use super::*;

    struct RecordingScanObserver {
        progress: Vec<LeftoverScanProgress>,
        cancel_after: Option<usize>,
    }

    impl RecordingScanObserver {
        fn new() -> Self {
            Self {
                progress: Vec::new(),
                cancel_after: None,
            }
        }
    }

    impl LeftoverScanObserver for RecordingScanObserver {
        fn progress(&mut self, progress: LeftoverScanProgress) {
            self.progress.push(progress);
        }

        fn should_cancel(&self) -> bool {
            self.cancel_after
                .is_some_and(|limit| self.progress.len() >= limit)
        }
    }

    struct CancellingSnapshotter;

    impl SnapshotSource for CancellingSnapshotter {
        fn capture(&self, _plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError> {
            Err(PlatformError::ScanCancelled)
        }

        fn capture_observed(
            &self,
            _plan: &SnapshotPlan,
            observer: &mut dyn SnapshotObserver,
        ) -> Result<UninstallSnapshot, PlatformError> {
            observer.progress(SnapshotProgress {
                phase: SnapshotPhase::Registry,
                completed_roots: 0,
                total_roots: 1,
                file_entries: 0,
                registry_entries: 0,
                current_location: None,
            });
            Err(PlatformError::ScanCancelled)
        }
    }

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
        let plan = snapshotter.plans.lock()[0].clone();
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
    fn global_scan_uses_uninstall_history_hints_as_review_only_name_matches() {
        let locations = locations();
        let discovery = FakeDiscovery {
            directories: HashMap::new(),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let mut snapshot = UninstallSnapshot::default();
        for path in [r"C:\Program Files\OldApp", r"C:\Program Files (x86)\OldApp"] {
            let item = entry(path, "root", false);
            snapshot.files.insert(item.normalized_path.clone(), item);
        }
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);
        let hints = vec!["OldApp".to_string()];

        let session = scan_global_leftovers_observed_with_hints(
            &[],
            &locations,
            &discovery,
            &snapshotter,
            &hints,
            &mut NoopLeftoverScanObserver,
        )
        .expect("global scan with history hints");
        assert_eq!(session.preview().items.len(), 2);
        assert_eq!(session.preview().counts().needs_review, 2);
        assert_eq!(session.preview().counts().safe_to_clean, 0);
        assert_eq!(session.summary().selected_count, 0);
        assert!(session.preview().items.iter().all(|item| {
            item.classification == LeftoverClass::NeedsReview
                && matches!(
                    &item.target,
                    LeftoverTarget::FileSystem(path)
                        if path == Path::new(r"C:\Program Files\OldApp")
                            || path == Path::new(r"C:\Program Files (x86)\OldApp")
                )
        }));

        let mut installed = app();
        installed.name = "OldApp".to_string();
        installed.install_location = Some(PathBuf::from(r"C:\Program Files\OldApp"));
        let session = scan_global_leftovers_observed_with_hints(
            &[installed],
            &locations,
            &discovery,
            &snapshotter,
            &hints,
            &mut NoopLeftoverScanObserver,
        )
        .expect("global scan with installed app");
        assert!(
            session.preview().items.is_empty(),
            "history hints for an app that is installed again must not surface leftovers"
        );
    }

    #[test]
    fn global_registry_discovery_uses_full_orphan_names_instead_of_vendor_tokens() {
        let discovery = FakeDiscovery {
            directories: HashMap::from([(
                PathBuf::from(r"C:\Program Files"),
                vec!["Microsoft SDKs".to_string(), "OldApp".to_string()],
            )]),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());

        scan_global_leftovers_with(&[], &locations(), &discovery, &snapshotter)
            .expect("global scan");

        let terms = discovery.terms.lock().clone();
        assert!(terms.iter().any(|term| term == "microsoft sdks"));
        assert!(terms.iter().any(|term| term == "oldapp"));
        assert!(
            terms
                .iter()
                .all(|term| !matches!(term.as_str(), "microsoft" | "sdks")),
            "global discovery must not flood registry matches with vendor tokens: {terms:?}"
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
            terms.iter().all(|term| !term.contains(r"c:\")),
            "global discovery searches by discovered names, not every planned path: {terms:?}"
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

    #[test]
    fn observed_global_scan_reports_ordered_phase_progress() {
        let discovery = FakeDiscovery {
            directories: HashMap::from([(
                PathBuf::from(r"C:\Program Files"),
                vec!["OldApp".to_string()],
            )]),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());
        let mut observer = RecordingScanObserver::new();

        scan_global_leftovers_observed_with(
            &[],
            &locations(),
            &discovery,
            &snapshotter,
            &mut observer,
        )
        .expect("observed global scan");

        let phases: Vec<_> = observer.progress.iter().map(|item| item.phase).collect();
        assert_eq!(phases.first(), Some(&LeftoverScanPhase::Discovering));
        assert!(phases.contains(&LeftoverScanPhase::SearchingRegistry));
        assert!(phases.contains(&LeftoverScanPhase::ScanningFiles));
        assert_eq!(phases.last(), Some(&LeftoverScanPhase::Evaluating));
        for pair in observer.progress.windows(2) {
            if pair[0].phase_index == pair[1].phase_index {
                assert!(
                    pair[1].completed_units >= pair[0].completed_units,
                    "progress went backwards: {:?} -> {:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
        assert!(
            observer
                .progress
                .iter()
                .any(|item| item.candidates_found > 0)
        );
        let last = observer.progress.last().expect("final progress");
        assert_eq!(last.completed_units, last.total_units);
        let plans = snapshotter.plans.lock();
        assert_eq!(plans.len(), 1);
        assert!(!plans[0].capture_registry_descendants);
    }

    #[test]
    fn observed_scan_cancels_without_capturing_a_partial_snapshot() {
        let discovery = FakeDiscovery {
            directories: HashMap::from([(
                PathBuf::from(r"C:\Program Files"),
                vec!["OldApp".to_string()],
            )]),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let snapshotter = FakeSnapshotter::with_snapshot(UninstallSnapshot::default());
        let mut global_observer = RecordingScanObserver {
            progress: Vec::new(),
            cancel_after: Some(1),
        };

        let error = scan_global_leftovers_observed_with(
            &[],
            &locations(),
            &discovery,
            &snapshotter,
            &mut global_observer,
        )
        .expect_err("cancelled global scan");

        assert!(matches!(
            error,
            AppError::ScanCancelled {
                phase: LeftoverScanPhase::Discovering
            }
        ));
        assert!(snapshotter.plans.lock().is_empty());

        let mut target_observer = RecordingScanObserver {
            progress: Vec::new(),
            cancel_after: Some(1),
        };
        let error = scan_leftovers_by_target_observed_with(
            "OldApp",
            &locations(),
            &discovery,
            &snapshotter,
            &mut target_observer,
        )
        .expect_err("cancelled target scan");
        assert!(matches!(
            error,
            AppError::ScanCancelled {
                phase: LeftoverScanPhase::Discovering
            }
        ));
        assert!(snapshotter.plans.lock().is_empty());
    }

    #[test]
    fn targeted_discovery_finds_two_level_vendor_directories_and_software_keys() {
        let locations = locations();
        let mut directories = HashMap::new();
        directories.insert(
            PathBuf::from(r"C:\ProgramData"),
            vec!["Contoso".to_string(), "Microsoft".to_string()],
        );
        directories.insert(
            PathBuf::from(r"C:\ProgramData\Contoso"),
            vec![
                "XY Suite III".to_string(),
                "OtherTool".to_string(),
                "ALL".to_string(),
            ],
        );

        let mut registry_keys = HashMap::new();
        registry_keys.insert(
            RegistryKeyRef::new(
                RegistryHive::LocalMachine,
                RegistryView::Registry32,
                "Software",
            )
            .key_id()
            .expect("sw key id"),
            vec![
                "Contoso".to_string(),
                "Classes".to_string(),
                "Policies".to_string(),
            ],
        );
        registry_keys.insert(
            RegistryKeyRef::new(
                RegistryHive::LocalMachine,
                RegistryView::Registry32,
                r"Software\Contoso",
            )
            .key_id()
            .expect("vendor key id"),
            vec!["XYSuite3".to_string(), "OtherTool".to_string()],
        );

        let discovery = FakeDiscovery {
            directories,
            registry_keys,
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };

        let mut snapshot = UninstallSnapshot::default();
        let leftover_dir = entry(
            r"C:\ProgramData\Contoso\XY Suite III",
            "XY Suite III",
            false,
        );
        snapshot
            .files
            .insert(leftover_dir.normalized_path.clone(), leftover_dir);
        let software_key = RegistrySnapshotEntry::key(
            RegistryHive::LocalMachine,
            RegistryView::Registry32,
            r"Software\Contoso\XYSuite3",
        );
        snapshot
            .registry
            .insert(software_key.id().expect("id"), software_key);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let installed = InstalledApp {
            id: "registry:hklm:32:{CONTOSO-GUID}".to_string(),
            name: "XY Suite 3".to_string(),
            version: Some("3.03.36".to_string()),
            publisher: Some("ContosoTek Computer Inc.".to_string()),
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry32,
                key: "{CONTOSO-GUID}".to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        };

        let mut observer = RecordingScanObserver::new();
        let session = scan_leftovers_observed_with(
            &installed,
            &locations,
            &discovery,
            &snapshotter,
            &mut observer,
        )
        .expect("targeted scan");

        let plan = snapshotter.plans.lock()[0].clone();
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\ProgramData\Contoso\XY Suite III")),
            "two-level vendor product folder should be discovered"
        );
        assert!(
            plan.paths.iter().all(|root| {
                root.path != Path::new(r"C:\ProgramData\Contoso")
                    && root.path != Path::new(r"C:\ProgramData\Contoso\OtherTool")
            }),
            "vendor container and unrelated sibling must never be added"
        );
        assert!(
            plan.registry
                .iter()
                .any(|root| root.key.path == r"Software\Contoso\XYSuite3"),
            "two-level Software\\Vendor\\Product key should be discovered"
        );
        assert!(
            plan.registry
                .iter()
                .all(|root| root.key.path != r"Software\Contoso"
                    && root.key.path != r"Software\Contoso\OtherTool"),
            "vendor Software key and unrelated sibling must never be added"
        );
        assert_eq!(session.preview().counts().needs_review, 2);
        assert_eq!(session.preview().counts().safe_to_clean, 0);
        assert_eq!(session.summary().selected_count, 0);

        let manual = scan_leftovers_by_target_with_discovery(
            "XY Suite 3",
            &locations,
            &discovery,
            &snapshotter,
        )
        .expect("manual scan");
        assert_eq!(manual.preview().counts().needs_review, 2);
        assert_eq!(manual.summary().selected_count, 0);
    }

    #[test]
    fn targeted_discovery_does_not_starve_later_roots_when_earlier_roots_are_large() {
        let locations = locations();
        let mut directories = HashMap::new();
        directories.insert(
            PathBuf::from(r"C:\Program Files"),
            (0..200).map(|i| format!("VendorA_{i:03}")).collect(),
        );
        directories.insert(
            PathBuf::from(r"C:\Program Files (x86)"),
            (0..100).map(|i| format!("VendorB_{i:03}")).collect(),
        );
        directories.insert(
            PathBuf::from(r"C:\ProgramData"),
            vec!["Contoso".to_string()],
        );
        directories.insert(
            PathBuf::from(r"C:\ProgramData\Contoso"),
            vec!["XY Suite III".to_string()],
        );

        let discovery = FakeDiscovery {
            directories,
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };

        let mut snapshot = UninstallSnapshot::default();
        let leftover_dir = entry(
            r"C:\ProgramData\Contoso\XY Suite III",
            "XY Suite III",
            false,
        );
        snapshot
            .files
            .insert(leftover_dir.normalized_path.clone(), leftover_dir);
        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);

        let manual = scan_leftovers_by_target_with_discovery(
            "XY Suite 3",
            &locations,
            &discovery,
            &snapshotter,
        )
        .expect("manual scan");

        let plan = snapshotter.plans.lock()[0].clone();
        assert!(
            plan.paths
                .iter()
                .any(|root| root.path == Path::new(r"C:\ProgramData\Contoso\XY Suite III")),
            "ProgramData must not be starved by earlier Program Files container counts"
        );
        assert_eq!(manual.preview().counts().needs_review, 1);
    }

    #[test]
    fn post_uninstall_scan_merges_newly_discovered_leftovers_while_keeping_diff() {
        let locations = locations();
        let installed = app();
        let before_plan = build_snapshot_plan(&installed, &locations);
        let mut before_snapshot = UninstallSnapshot::default();
        let removed_exe = entry(r"C:\Program Files\Contoso\app.exe", "app.exe", false);
        before_snapshot
            .files
            .insert(removed_exe.normalized_path.clone(), removed_exe);
        let before = LeftoverSnapshotSession {
            locations: locations.clone(),
            plan: before_plan,
            snapshot: before_snapshot,
        };

        let mut directories = HashMap::new();
        directories.insert(
            PathBuf::from(r"C:\ProgramData"),
            vec!["ContosoVendor".to_string()],
        );
        directories.insert(
            PathBuf::from(r"C:\ProgramData\ContosoVendor"),
            vec!["Contoso".to_string()],
        );
        let discovery = FakeDiscovery {
            directories,
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };

        let mut after_snapshot = UninstallSnapshot::default();
        let post_dir = entry(r"C:\ProgramData\ContosoVendor\Contoso", "Contoso", false);
        after_snapshot
            .files
            .insert(post_dir.normalized_path.clone(), post_dir);
        let snapshotter = FakeSnapshotter::with_snapshot(after_snapshot);

        let mut observer = RecordingScanObserver::new();
        let session = scan_leftovers_after_uninstall_observed_with(
            &installed,
            Some(&before),
            &locations,
            &discovery,
            &snapshotter,
            &mut observer,
        )
        .expect("post-uninstall scan");

        assert_eq!(session.preview().counts().needs_review, 1);
        assert_eq!(session.diff().expect("diff").removed_files.len(), 1);
    }

    #[test]
    fn observed_scan_maps_snapshot_cancellation_to_its_phase() {
        let discovery = FakeDiscovery {
            directories: HashMap::new(),
            registry_keys: HashMap::new(),
            candidates: Vec::new(),
            terms: Mutex::new(Vec::new()),
            fail: false,
        };
        let mut observer = RecordingScanObserver::new();

        let error = scan_leftovers_by_target_observed_with(
            "OldApp",
            &locations(),
            &discovery,
            &CancellingSnapshotter,
            &mut observer,
        )
        .expect_err("cancelled snapshot");

        assert!(matches!(
            error,
            AppError::ScanCancelled {
                phase: LeftoverScanPhase::ScanningRegistry
            }
        ));
    }

    #[test]
    fn verify_selected_leftovers_snapshots_only_selected_targets_and_drops_vanished() {
        let locations = locations();
        let kept_path = r"C:\Program Files\Contoso";
        let vanished_path = r"C:\Users\Contoso\AppData\Local\Contoso";
        let unselected_path = r"C:\ProgramData\Contoso";

        let initial_report = LeftoverReport {
            app_id: "scan:contoso".to_string(),
            app_name: "Contoso".to_string(),
            items: vec![
                unis_core::ClassifiedLeftover {
                    candidate: LeftoverCandidate::filesystem(
                        kept_path,
                        LeftoverSource::InstallLocation,
                        OwnershipEvidence::RegisteredInstallLocation,
                        unis_core::PathFacts::default(),
                    ),
                    classification: unis_core::LeftoverClass::SafeToClean,
                    reason: unis_core::LeftoverReason::RegisteredInstallLocation,
                    observed_size_bytes: Some(128),
                },
                unis_core::ClassifiedLeftover {
                    candidate: LeftoverCandidate::filesystem(
                        vanished_path,
                        LeftoverSource::ApplicationData,
                        OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: unis_core::LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(256),
                },
                unis_core::ClassifiedLeftover {
                    candidate: LeftoverCandidate::filesystem(
                        unselected_path,
                        LeftoverSource::ApplicationData,
                        OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: unis_core::LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(512),
                },
            ],
            diff: None,
        };
        let mut session = LeftoverPreviewSession::from_report(&initial_report);
        let vanished_key = LeftoverTarget::FileSystem(PathBuf::from(vanished_path)).sort_key();
        session
            .set_selected(&vanished_key, true)
            .expect("select vanished item");
        assert_eq!(session.summary().selected_count, 2);

        let mut live_snapshot = UninstallSnapshot::default();
        let mut live_kept = entry(kept_path, "Contoso", false);
        live_kept.size = 4096;
        live_snapshot
            .files
            .insert(live_kept.normalized_path.clone(), live_kept);
        let snapshotter = FakeSnapshotter::with_snapshot(live_snapshot);

        let mut observer = RecordingScanObserver::new();
        let verified = verify_selected_leftovers_observed_with(
            &session,
            &locations,
            &snapshotter,
            &mut observer,
        )
        .expect("verify selected");

        let captured_plan = snapshotter.plans.lock()[0].clone();
        assert!(!captured_plan.capture_file_descendants);
        assert!(!captured_plan.capture_registry_descendants);
        assert_eq!(
            captured_plan.paths.len(),
            2,
            "unselected targets must not be snapshotted"
        );
        assert_eq!(verified.summary().selected_count, 1);
        assert_eq!(verified.preview().items.len(), 2);
        let kept_key = LeftoverTarget::FileSystem(PathBuf::from(kept_path)).sort_key();
        assert_eq!(
            verified
                .preview()
                .item(&kept_key)
                .expect("kept item")
                .size_bytes,
            Some(4096)
        );
        assert!(verified.preview().item(&vanished_key).is_none());
        let unselected_key = LeftoverTarget::FileSystem(PathBuf::from(unselected_path)).sort_key();
        assert!(verified.preview().item(&unselected_key).is_some());
    }

    struct P1FakeDiscovery {
        shortcuts: Vec<unis_core::DiscoveredShortcut>,
        tasks: Vec<unis_core::DiscoveredScheduledTask>,
        registry_candidates: Vec<RegistryScanCandidate>,
    }

    impl LeftoverLocationDiscovery for P1FakeDiscovery {
        fn child_directories(&self, _root: &Path) -> Result<Vec<String>, PlatformError> {
            Ok(Vec::new())
        }

        fn registry_candidates(
            &self,
            _terms: &[String],
        ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
            Ok(self.registry_candidates.clone())
        }

        fn shortcuts_observed(
            &self,
            _root: &Path,
            _observer: &mut dyn unis_platform::LeftoverDiscoveryObserver,
        ) -> Result<Vec<unis_core::DiscoveredShortcut>, PlatformError> {
            Ok(self.shortcuts.clone())
        }

        fn scheduled_tasks_observed(
            &self,
            _tasks_root: &Path,
            _observer: &mut dyn unis_platform::LeftoverDiscoveryObserver,
        ) -> Result<Vec<unis_core::DiscoveredScheduledTask>, PlatformError> {
            Ok(self.tasks.clone())
        }
    }

    #[test]
    fn observation_scan_discovers_associated_shortcuts_tasks_and_startup_entries() {
        let locations = locations();
        let shortcut_obs = OwnerObservation::shortcut(
            unis_core::ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\AcmePop.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\AcmePop\pop.exe")),
                arguments: None,
                working_dir: Some(PathBuf::from(r"C:\Program Files\AcmePop")),
                target_exists: true,
            },
            Some(unis_core::PeVersionInfo {
                company_name: Some("AcmeCorp".to_string()),
                product_name: Some("AcmePop".to_string()),
                file_description: None,
            }),
        );
        let run_key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
        );
        let discovery = P1FakeDiscovery {
            shortcuts: vec![unis_core::DiscoveredShortcut {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\AcmePop.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\AcmePop\pop.exe")),
                arguments: None,
            }],
            tasks: vec![unis_core::DiscoveredScheduledTask {
                task_path: PathBuf::from(r"C:\Windows\System32\Tasks\AcmeCorp\PopLauncher"),
                relative_name: r"AcmeCorp\PopLauncher".to_string(),
                actions: vec![unis_core::ParsedTaskAction {
                    command: r"C:\Program Files\AcmePop\pop.exe".to_string(),
                    arguments: None,
                }],
            }],
            registry_candidates: vec![RegistryScanCandidate {
                key: run_key.clone(),
                value_name: Some("AcmePopTray".to_string()),
            }],
        };

        let mut snapshot = UninstallSnapshot::default();
        for (p, kind) in [
            (r"C:\Program Files\AcmePop", FilesystemKind::Directory),
            (
                r"C:\Users\Contoso\Desktop\AcmePop.lnk",
                FilesystemKind::File,
            ),
            (
                r"C:\Windows\System32\Tasks\AcmeCorp\PopLauncher",
                FilesystemKind::File,
            ),
        ] {
            let mut item = entry(p, "item", false);
            item.kind = kind;
            snapshot.files.insert(item.normalized_path.clone(), item);
        }
        let run_entry = RegistrySnapshotEntry::value(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            "AcmePopTray",
            1,
            b"C:\\Program Files\\AcmePop\\pop.exe".to_vec(),
        );
        snapshot
            .registry
            .insert(run_entry.id().expect("id"), run_entry);

        let snapshotter = FakeSnapshotter::with_snapshot(snapshot);
        let mut observer = RecordingScanObserver::new();
        let session = scan_leftovers_for_observation_observed_with(
            &shortcut_obs,
            &locations,
            &discovery,
            &snapshotter,
            &mut observer,
        )
        .expect("observation association scan");

        assert_eq!(session.preview().counts().safe_to_clean, 0);
        assert_eq!(session.preview().counts().needs_review, 4);
        assert!(
            session
                .preview()
                .items
                .iter()
                .any(|i| i.source == LeftoverSource::ScheduledTask)
        );
        assert!(
            session
                .preview()
                .items
                .iter()
                .any(|i| i.source == LeftoverSource::StartupEntry)
        );
    }
}
