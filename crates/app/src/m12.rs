//! M12 post-1.0 cleanup intelligence use cases: 404 broken-reference sweeper,
//! in-place cache slimming & config reset, user-registered portable app directories,
//! and static shared-runtime advisor.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use unis_core::{
    BackupManifest, BrokenRefBackupSnapshot, BrokenRefCandidate, BrokenRefCleanupOutcome,
    BrokenRefKind, BrokenRefSweepReport, ClassifiedLeftover, ELEVATION_PROTOCOL_VERSION,
    ElevatedCleanupMode, ElevatedCleanupRequest, ElevatedCleanupResponse, InstalledApp,
    LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport, LeftoverSource,
    LeftoverTarget, OwnershipEvidence, PathFacts, PortableAppEntry, RegistryHive, RegistryKeyRef,
    RegistryView, RuntimeAdvisory, SemanticCategory, SlimmingPlan, UiSettings, VolumeDisposition,
    build_slimming_plan, normalize_backup_targets, validate_portable_root_registration,
};
use unis_platform::{
    BackupRequest, BackupRunOutcome, BackupStore, BrokenRefScanObserver, CleanupElevationBroker,
    DirectDeleteOutcome, DirectDeleteStore, RuntimeAnalysisObserver, SizeLimits,
    WindowsBackupStore, WindowsCleanupElevationBroker, analyze_installed_runtimes,
    analyze_installed_runtimes_observed, calculate_directory_size, default_backup_root,
    discover_portable_apps as platform_discover_portable_apps, read_broken_user_path,
    remove_dir_from_path_value, save_broken_ref_backup, scan_broken_references,
    scan_broken_references_observed, write_broken_user_path,
};

use crate::AppError;
use crate::leftover::LeftoverPreviewSession;

/// Outcome of a cancellable read-only auxiliary scan.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuxScanError {
    #[error("scan cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// Scan the PC read-only for dead `PATH`, Shell verb, URL protocol, and optional Firewall refs.
pub fn scan_broken_refs(include_firewall: bool, skip_offline_drives: bool) -> BrokenRefSweepReport {
    scan_broken_references(include_firewall, skip_offline_drives)
}

/// Scan broken references while reporting phases and accepting cancellation.
pub fn scan_broken_refs_observed(
    include_firewall: bool,
    skip_offline_drives: bool,
    observer: &mut dyn BrokenRefScanObserver,
) -> Result<BrokenRefSweepReport, AuxScanError> {
    match scan_broken_references_observed(include_firewall, skip_offline_drives, observer) {
        Ok(report) => Ok(report),
        Err(unis_platform::PlatformError::ScanCancelled) => Err(AuxScanError::Cancelled),
        Err(error) => Err(AuxScanError::Failed(error.to_string())),
    }
}

/// Create a quarantine backup snapshot of actionable broken references before sweeping.
pub fn backup_broken_refs(
    report: &BrokenRefSweepReport,
) -> Result<BrokenRefBackupSnapshot, AppError> {
    let actionable: Vec<_> = report
        .broken
        .iter()
        .filter(|c| c.actionable)
        .cloned()
        .collect();
    backup_broken_ref_candidates(&actionable)
}

/// Persist a quarantine snapshot for the selected actionable broken references.
pub fn backup_broken_ref_candidates(
    candidates: &[BrokenRefCandidate],
) -> Result<BrokenRefBackupSnapshot, AppError> {
    let root = default_backup_root().ok_or(unis_platform::PlatformError::BackupRootUnavailable)?;
    let actionable: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.actionable)
        .cloned()
        .collect();
    save_broken_ref_backup(&root, &actionable).map_err(AppError::from)
}

/// Remove selected broken references. When `backup` is true, a standard
/// quarantine manifest is created before any registry change so the affected
/// PATH value, registry keys, or firewall rule values can be restored later.
pub fn clean_broken_refs(
    candidates: &[BrokenRefCandidate],
    backup: bool,
) -> Result<BrokenRefCleanupOutcome, AppError> {
    let sandbox = sandbox_root();
    clean_broken_refs_with_sandbox(candidates, backup, sandbox.as_deref())
}

fn clean_broken_refs_with_sandbox(
    candidates: &[BrokenRefCandidate],
    backup: bool,
    sandbox: Option<&Path>,
) -> Result<BrokenRefCleanupOutcome, AppError> {
    let actionable: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            candidate.actionable
                && candidate.volume == VolumeDisposition::FixedLocal
                && !candidate.target_path.trim().is_empty()
        })
        .cloned()
        .collect();
    if actionable.is_empty() {
        return Ok(BrokenRefCleanupOutcome::default());
    }

    if let Some(sandbox) = sandbox {
        return clean_broken_refs_sandboxed(&actionable, backup, sandbox);
    }

    // Re-check existence right before cleanup so a reference that became valid
    // after the scan is never removed.
    let (still_broken, stale): (Vec<_>, Vec<_>) = actionable
        .into_iter()
        .partition(|candidate| !Path::new(&candidate.target_path).exists());
    let mut skipped = stale.len();
    if still_broken.is_empty() {
        return Ok(BrokenRefCleanupOutcome {
            removed: 0,
            skipped,
            backup_id: None,
        });
    }

    let registry_candidates: Vec<_> = still_broken
        .iter()
        .filter(|candidate| candidate.kind != BrokenRefKind::UserPathEntry)
        .cloned()
        .collect();
    let path_candidates: Vec<_> = still_broken
        .iter()
        .filter(|candidate| candidate.kind == BrokenRefKind::UserPathEntry)
        .collect();

    // Validate every registry target before touching anything.
    let mut registry_targets = Vec::with_capacity(registry_candidates.len());
    for candidate in &registry_candidates {
        registry_targets.push(
            registry_target_for(candidate)
                .ok_or(unis_platform::PlatformError::BackupUnsafeTarget)?,
        );
    }
    let registry_targets = normalize_backup_targets(&registry_targets);

    let original_path = if path_candidates.is_empty() {
        None
    } else {
        read_broken_user_path(None)?
    };
    let path_filter = original_path
        .as_deref()
        .map(|value| filter_broken_path_entries(value, &path_candidates));

    let mut removed = 0usize;
    let mut backup_id = None;

    if backup {
        let targets = broken_ref_cleanup_targets(
            &registry_targets,
            path_filter
                .as_ref()
                .is_some_and(|filter| filter.removed > 0),
        );
        let capture = if targets.is_empty() {
            BackupCapture::default()
        } else {
            backup_targets(&targets)?
        };
        backup_id = capture.backup_id.clone();

        let (registry_removed, registry_skipped) =
            delete_captured_registry_targets(&registry_targets, &capture, delete_registry_targets)?;
        removed += registry_removed;
        skipped += registry_skipped;

        match path_filter {
            Some(filter) if filter.removed > 0 => {
                if capture.contains(&user_path_target()) {
                    if let Err(error) = write_broken_user_path(None, &filter.value) {
                        if let Some(id) = backup_id.as_deref()
                            && let Ok(store) = WindowsBackupStore::default_location()
                        {
                            let _ = store.restore_selected(id, &[user_path_target()], true);
                        }
                        return Err(error.into());
                    }
                    removed += filter.removed;
                    skipped += filter.skipped;
                } else {
                    skipped += path_candidates.len();
                }
            }
            Some(filter) => {
                skipped += filter.skipped;
            }
            None => {
                skipped += path_candidates.len();
            }
        }
    } else {
        // Registry operations may need one-shot elevation; run them before the
        // per-user PATH edit so a rejected UAC prompt leaves PATH untouched.
        if !registry_targets.is_empty() {
            let (registry_removed, registry_skipped) = delete_registry_targets(registry_targets)?;
            removed += registry_removed;
            skipped += registry_skipped;
        }
        match path_filter {
            Some(filter) => {
                if filter.removed > 0 {
                    write_broken_user_path(None, &filter.value)?;
                }
                removed += filter.removed;
                skipped += filter.skipped;
            }
            None => {
                skipped += path_candidates.len();
            }
        }
    }

    Ok(BrokenRefCleanupOutcome {
        removed,
        skipped,
        backup_id,
    })
}

fn broken_ref_cleanup_targets(
    registry_targets: &[LeftoverTarget],
    include_user_path: bool,
) -> Vec<LeftoverTarget> {
    let mut targets = registry_targets.to_vec();
    if include_user_path {
        targets.push(user_path_target());
    }
    normalize_backup_targets(&targets)
}

fn user_path_target() -> LeftoverTarget {
    LeftoverTarget::RegistryValue {
        key: RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            "Environment",
        ),
        name: "Path".to_string(),
    }
}

fn normalize_path_entry(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

struct PathFilterOutcome {
    value: String,
    removed: usize,
    skipped: usize,
}

fn filter_broken_path_entries(
    original: &str,
    candidates: &[&BrokenRefCandidate],
) -> PathFilterOutcome {
    let mut value = original.to_string();
    let mut removed = 0usize;
    let mut skipped = 0usize;
    let mut removed_values = BTreeSet::new();
    for candidate in candidates {
        let normalized = normalize_path_entry(&candidate.raw_value);
        if normalized.is_empty() || candidate.raw_value.contains(';') {
            skipped += 1;
            continue;
        }
        let present = original
            .split(';')
            .any(|segment| normalize_path_entry(segment) == normalized);
        if !present {
            skipped += 1;
            continue;
        }
        if removed_values.insert(normalized) {
            let (updated, _) = remove_dir_from_path_value(&value, Path::new(&candidate.raw_value));
            value = updated;
        }
        removed += 1;
    }
    PathFilterOutcome {
        value,
        removed,
        skipped,
    }
}

fn sandbox_root() -> Option<PathBuf> {
    std::env::var_os("UNIS_SANDBOX_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn clean_broken_refs_sandboxed(
    candidates: &[BrokenRefCandidate],
    backup: bool,
    sandbox: &Path,
) -> Result<BrokenRefCleanupOutcome, AppError> {
    let backup_id = if backup {
        Some(save_broken_ref_backup(&sandbox.join("backups"), candidates)?.backup_id)
    } else {
        None
    };
    let dir = sandbox.join("broken-refs");
    fs::create_dir_all(&dir).map_err(|_| unis_platform::PlatformError::BackupIo)?;
    let mut removed = 0usize;
    let mut skipped = 0usize;

    let path_candidates: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.kind == BrokenRefKind::UserPathEntry)
        .collect();
    if !path_candidates.is_empty() {
        if let Some(original) = read_broken_user_path(Some(sandbox))? {
            let filter = filter_broken_path_entries(&original, &path_candidates);
            if filter.removed > 0 {
                write_broken_user_path(Some(sandbox), &filter.value)?;
            }
            removed += filter.removed;
            skipped += filter.skipped;
        } else {
            skipped += path_candidates.len();
        }
    }

    let registry_candidates: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.kind != BrokenRefKind::UserPathEntry)
        .collect();
    for candidate in &registry_candidates {
        registry_target_for(candidate).ok_or(unis_platform::PlatformError::BackupUnsafeTarget)?;
    }
    removed += registry_candidates.len();

    let payload = registry_candidates
        .iter()
        .map(|candidate| format!("{}\t{}\n", candidate.id, candidate.target_path))
        .collect::<String>();
    fs::write(dir.join("sandbox-cleanup.txt"), payload)
        .map_err(|_| unis_platform::PlatformError::BackupIo)?;
    Ok(BrokenRefCleanupOutcome {
        removed,
        skipped,
        backup_id,
    })
}

fn registry_target_for(candidate: &BrokenRefCandidate) -> Option<LeftoverTarget> {
    match candidate.kind {
        BrokenRefKind::UserPathEntry => None,
        BrokenRefKind::ShellContextVerb => {
            const BASES: [&str; 3] = [
                r"*\shell",
                r"Directory\shell",
                r"Directory\Background\shell",
            ];
            for base in BASES {
                let prefix = format!(r"HKCU\Software\Classes\{base}\");
                let Some(rest) = candidate.source_location.strip_prefix(&prefix) else {
                    continue;
                };
                let Some(verb) = rest.strip_suffix(r"\command") else {
                    continue;
                };
                if !is_safe_registry_segment(verb) {
                    return None;
                }
                return Some(LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    format!(r"Software\Classes\{base}\{verb}"),
                )));
            }
            None
        }
        BrokenRefKind::UrlProtocolHandler => {
            let scheme = candidate
                .source_location
                .strip_prefix(r"HKCU\Software\Classes\")?
                .strip_suffix(r"\shell\open\command")?;
            if !is_valid_url_scheme(scheme) || scheme.eq_ignore_ascii_case("Directory") {
                return None;
            }
            Some(LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                format!(r"Software\Classes\{scheme}"),
            )))
        }
        BrokenRefKind::FirewallRule => {
            const PREFIX: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\";
            let name = candidate.source_location.strip_prefix(PREFIX)?;
            if name.is_empty() || name.len() > 1024 || name.contains(['\0', '\\']) {
                return None;
            }
            Some(LeftoverTarget::RegistryValue {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
                ),
                name: name.to_string(),
            })
        }
    }
}

fn is_safe_registry_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment != "*"
        && !segment.contains(['\\', '/', '\0'])
}

fn is_valid_url_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

#[derive(Default)]
struct BackupCapture {
    backup_id: Option<String>,
    captured: BTreeSet<String>,
}

impl BackupCapture {
    fn from_manifest(manifest: BackupManifest) -> Self {
        Self {
            captured: manifest
                .entries
                .iter()
                .map(|entry| entry.target.sort_key())
                .collect(),
            backup_id: Some(manifest.id),
        }
    }

    fn contains(&self, target: &LeftoverTarget) -> bool {
        self.captured.contains(&target.sort_key())
    }
}

fn delete_captured_registry_targets(
    targets: &[LeftoverTarget],
    capture: &BackupCapture,
    mut delete: impl FnMut(Vec<LeftoverTarget>) -> Result<(usize, usize), AppError>,
) -> Result<(usize, usize), AppError> {
    let (captured, uncaptured): (Vec<_>, Vec<_>) = targets
        .iter()
        .cloned()
        .partition(|target| capture.contains(target));
    let skipped = uncaptured.len();
    if captured.is_empty() {
        return Ok((0, skipped));
    }
    let (removed, deletion_skipped) = delete(captured)?;
    Ok((removed, skipped + deletion_skipped))
}

fn target_is_machine(target: &LeftoverTarget) -> bool {
    match target {
        LeftoverTarget::RegistryKey(key) => key.hive == RegistryHive::LocalMachine,
        LeftoverTarget::RegistryValue { key, .. } => key.hive == RegistryHive::LocalMachine,
        LeftoverTarget::FileSystem(_) => false,
    }
}

fn backup_targets(targets: &[LeftoverTarget]) -> Result<BackupCapture, AppError> {
    if targets.is_empty() {
        return Ok(BackupCapture::default());
    }
    let store = WindowsBackupStore::default_location()?;
    if targets.iter().any(target_is_machine) {
        let request = ElevatedCleanupRequest {
            version: ELEVATION_PROTOCOL_VERSION,
            mode: ElevatedCleanupMode::Backup,
            app_id: None,
            app_name: Some("Broken references".to_string()),
            backup_root: store.root().to_path_buf(),
            targets: targets.to_vec(),
        };
        return match WindowsCleanupElevationBroker.run_cleanup(&request) {
            Ok(ElevatedCleanupResponse::BackupCompleted { manifest, .. }) => {
                Ok(BackupCapture::from_manifest(manifest))
            }
            Ok(ElevatedCleanupResponse::NothingToDo) => Ok(BackupCapture::default()),
            Ok(ElevatedCleanupResponse::Failed { message, .. }) => {
                Err(AppError::ElevatedCleanupFailed {
                    deleted_targets: 0,
                    skipped_targets: 0,
                    message,
                })
            }
            Ok(ElevatedCleanupResponse::PermanentDeleted { .. }) => {
                Err(AppError::UnexpectedElevatedOutcome)
            }
            Err(error) => Err(error.into()),
        };
    }
    let request = BackupRequest {
        app_id: None,
        app_name: Some("Broken references".to_string()),
        targets: targets.to_vec(),
    };
    match store.backup(&request)? {
        BackupRunOutcome::Completed { manifest, .. } => Ok(BackupCapture::from_manifest(manifest)),
        BackupRunOutcome::NothingToDo => Ok(BackupCapture::default()),
        BackupRunOutcome::Cancelled(_) => Err(AppError::ElevationRejected),
    }
}

fn delete_registry_targets(targets: Vec<LeftoverTarget>) -> Result<(usize, usize), AppError> {
    let store = WindowsBackupStore::default_location()?;
    let backup_root = store.root().to_path_buf();
    let needs_elevation = targets.iter().any(target_is_machine);
    if needs_elevation {
        return delete_registry_targets_elevated(targets, backup_root);
    }
    match store.delete_targets(&targets) {
        Ok(DirectDeleteOutcome::Completed {
            deleted_targets,
            skipped_targets,
        }) => Ok((deleted_targets, skipped_targets)),
        Ok(DirectDeleteOutcome::NothingToDo) => Ok((0, targets.len())),
        Ok(DirectDeleteOutcome::Cancelled { .. }) => Err(AppError::ElevationRejected),
        Ok(DirectDeleteOutcome::Failed {
            deleted_targets,
            skipped_targets,
            error,
        }) if is_access_denied_error(&error) && deleted_targets == 0 && skipped_targets == 0 => {
            delete_registry_targets_elevated(targets, backup_root)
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
        Err(error) if is_access_denied_error(&error) => {
            delete_registry_targets_elevated(targets, backup_root)
        }
        Err(error) => Err(error.into()),
    }
}

fn delete_registry_targets_elevated(
    targets: Vec<LeftoverTarget>,
    backup_root: PathBuf,
) -> Result<(usize, usize), AppError> {
    let target_count = targets.len();
    let request = ElevatedCleanupRequest {
        version: ELEVATION_PROTOCOL_VERSION,
        mode: ElevatedCleanupMode::Permanent,
        app_id: None,
        app_name: Some("Broken references".to_string()),
        backup_root,
        targets,
    };
    match WindowsCleanupElevationBroker.run_cleanup(&request) {
        Ok(ElevatedCleanupResponse::PermanentDeleted {
            deleted_targets,
            skipped_targets,
        }) => Ok((deleted_targets, skipped_targets)),
        Ok(ElevatedCleanupResponse::NothingToDo) => Ok((0, target_count)),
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
        Err(error) => Err(error.into()),
    }
}

fn is_access_denied_error(error: &unis_platform::PlatformError) -> bool {
    matches!(
        error,
        unis_platform::PlatformError::AccessDenied
            | unis_platform::PlatformError::BackupRegistry { code: 5 }
    )
}

/// Discover cache, log, and config subdirectories under an installed app's associated AppData
/// folders and build a safe [`SlimmingPlan`] (never selecting `UserDataOrSaves`).
pub fn plan_app_slimming(app: &InstalledApp, include_config: bool) -> SlimmingPlan {
    let mut discovered = Vec::new();
    let cancel = AtomicBool::new(false);
    let limits = SizeLimits {
        max_entries: 6_000,
        max_depth: 5,
    };

    let locations = unis_platform::current_system_locations();
    let mut roots = Vec::new();
    for base in [
        locations.local_app_data.as_deref(),
        locations.roaming_app_data.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let direct = base.join(&app.name);
        if direct.is_dir() {
            roots.push(direct);
        }
        if let Some(pub_name) = app.publisher.as_deref() {
            let nested = base.join(pub_name).join(&app.name);
            if nested.is_dir() {
                roots.push(nested);
            }
        }
    }

    for root in roots {
        collect_slimming_children(&root, &limits, &cancel, &mut discovered);
    }
    build_slimming_plan(&app.id, &app.name, &discovered, include_config)
}

/// Build a leftover-style review session for a slimming plan so verified cache
/// and log folders flow through the standard quarantine backup and cleanup
/// pipeline.
///
/// Cache and log candidates map to `SafeToClean`, configuration candidates to
/// `NeedsReview`, and suspected user data to `Protected`. The resulting
/// selection mirrors each candidate's `selected` flag in the plan, so
/// configuration items are only selected when the plan opted into them.
pub fn slimming_session(plan: &SlimmingPlan) -> LeftoverPreviewSession {
    let mut items = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        let classification = match item.category {
            SemanticCategory::CacheOrTemp | SemanticCategory::LogsOrDumps => {
                LeftoverClass::SafeToClean
            }
            SemanticCategory::Config => LeftoverClass::NeedsReview,
            SemanticCategory::UserDataOrSaves => LeftoverClass::Protected,
            SemanticCategory::ProgramBinary
            | SemanticCategory::SystemIntegration
            | SemanticCategory::Other => continue,
        };
        let reason = if classification == LeftoverClass::Protected {
            LeftoverReason::ProtectedApplicationData
        } else {
            LeftoverReason::OwnedApplicationData
        };
        items.push(ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target: LeftoverTarget::FileSystem(PathBuf::from(&item.path)),
                source: LeftoverSource::ApplicationData,
                ownership: OwnershipEvidence::NameMatch,
                path_facts: Some(PathFacts::default()),
            },
            classification,
            reason,
            observed_size_bytes: Some(item.size_bytes),
        });
    }
    let report = LeftoverReport {
        app_id: plan.app_id.clone(),
        app_name: plan.app_name.clone(),
        items,
        diff: None,
    };
    let mut session = LeftoverPreviewSession::from_report(&report);
    for item in &plan.items {
        if !item.selected || item.blocked_reason.is_some() {
            continue;
        }
        let key = LeftoverTarget::FileSystem(PathBuf::from(&item.path)).sort_key();
        let _ = session.set_selected(&key, true);
    }
    session
}

fn collect_slimming_children(
    root: &Path,
    limits: &SizeLimits,
    cancel: &AtomicBool,
    out: &mut Vec<(String, u64)>,
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten().take(128) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let size = if meta.is_dir() {
            calculate_directory_size(&path, cancel, *limits).bytes
        } else {
            meta.len()
        };
        out.push((path.display().to_string(), size));
    }
}

/// Discover portable applications inside user-registered container directories.
pub fn discover_registered_portable_apps(roots: &[String]) -> Vec<PortableAppEntry> {
    platform_discover_portable_apps(roots)
}

/// Validate and register a new portable-apps root folder in `UiSettings`.
pub fn register_portable_root(settings: &mut UiSettings, raw_root: &str) -> Result<String, String> {
    let validated = validate_portable_root_registration(raw_root).map_err(ToString::to_string)?;
    if !settings
        .portable_roots
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&validated))
    {
        settings.portable_roots.push(validated.clone());
    }
    Ok(validated)
}

/// Run the on-demand static shared-runtime advisor across `apps`.
pub fn analyze_shared_runtimes(apps: &[InstalledApp]) -> Vec<RuntimeAdvisory> {
    analyze_installed_runtimes(apps)
}

/// Run the shared-runtime advisor while reporting progress and accepting cancellation.
pub fn analyze_shared_runtimes_observed(
    apps: &[InstalledApp],
    observer: &mut dyn RuntimeAnalysisObserver,
) -> Result<Vec<RuntimeAdvisory>, AuxScanError> {
    match analyze_installed_runtimes_observed(apps, observer) {
        Ok(advisories) => Ok(advisories),
        Err(unis_platform::PlatformError::ScanCancelled) => Err(AuxScanError::Cancelled),
        Err(error) => Err(AuxScanError::Failed(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unis_core::SlimmingCandidate;

    fn candidate(
        id: &str,
        kind: BrokenRefKind,
        source_location: &str,
        raw_value: &str,
        target_path: &str,
    ) -> BrokenRefCandidate {
        BrokenRefCandidate {
            id: id.to_string(),
            kind,
            source_location: source_location.to_string(),
            raw_value: raw_value.to_string(),
            target_path: target_path.to_string(),
            volume: VolumeDisposition::FixedLocal,
            actionable: true,
            note: String::new(),
        }
    }

    #[test]
    fn normalize_path_entry_matches_windows_segment_rules() {
        assert_eq!(
            normalize_path_entry(r#"  "C:\Tools\Gone\"  "#),
            r"c:\tools\gone"
        );
        assert_eq!(
            normalize_path_entry(r"%USERPROFILE%\bin/"),
            r"%userprofile%\bin"
        );
    }

    #[test]
    fn registry_target_for_accepts_only_known_shell_and_url_shapes() {
        for base in [
            r"*\shell",
            r"Directory\shell",
            r"Directory\Background\shell",
        ] {
            let source = format!(r"HKCU\Software\Classes\{base}\Contoso\command");
            let item = candidate(
                "shell",
                BrokenRefKind::ShellContextVerb,
                &source,
                "",
                r"C:\Gone",
            );
            let target = registry_target_for(&item).expect("shell target");
            assert_eq!(
                target,
                LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    format!(r"Software\Classes\{base}\Contoso"),
                ))
            );
        }

        let url = candidate(
            "url",
            BrokenRefKind::UrlProtocolHandler,
            r"HKCU\Software\Classes\contoso+app\shell\open\command",
            "",
            r"C:\Gone",
        );
        assert_eq!(
            registry_target_for(&url),
            Some(LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Classes\contoso+app",
            )))
        );

        for source in [
            r"HKCU\Software\Classes\*\command",
            r"HKCU\Software\Classes\*\shell\..\command",
            r"HKCU\Software\Classes\*\shell\Contoso\extra\command",
            r"HKCU\Software\Classes\Directory\shell\..\command",
        ] {
            let item = candidate(
                "bad",
                BrokenRefKind::ShellContextVerb,
                source,
                "",
                r"C:\Gone",
            );
            assert!(registry_target_for(&item).is_none(), "source: {source}");
        }

        for source in [
            r"HKCU\Software\Classes\*\shell\open\command",
            r"HKCU\Software\Classes\..\shell\open\command",
            r"HKCU\Software\Classes\bad scheme\shell\open\command",
            r"HKCU\Software\Classes\Directory\shell\open\command",
        ] {
            let item = candidate(
                "bad",
                BrokenRefKind::UrlProtocolHandler,
                source,
                "",
                r"C:\Gone",
            );
            assert!(registry_target_for(&item).is_none(), "source: {source}");
        }
    }

    #[test]
    fn registry_target_for_firewall_rule_stays_inside_firewall_key() {
        let valid = candidate(
            "fw",
            BrokenRefKind::FirewallRule,
            r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\{Contoso}",
            "",
            r"C:\Gone\app.exe",
        );
        assert_eq!(
            registry_target_for(&valid),
            Some(LeftoverTarget::RegistryValue {
                key: RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
                ),
                name: "{Contoso}".to_string(),
            })
        );

        for source in [
            r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\",
            r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules\Contoso\Nested",
            r"HKLM\Software\Contoso",
        ] {
            let item = candidate("bad", BrokenRefKind::FirewallRule, source, "", r"C:\Gone");
            assert!(registry_target_for(&item).is_none(), "source: {source}");
        }
    }

    #[test]
    fn backup_targets_keep_one_user_path_value_for_many_entries() {
        let targets = broken_ref_cleanup_targets(&[], true);
        assert_eq!(targets, vec![user_path_target()]);
    }

    #[test]
    fn backup_cleanup_deletes_only_captured_registry_targets() {
        let captured = LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Classes\*\shell\Contoso",
        ));
        let vanished = LeftoverTarget::RegistryValue {
            key: RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                "Environment",
            ),
            name: "ContosoGone".to_string(),
        };
        let capture = BackupCapture {
            backup_id: Some("backup".to_string()),
            captured: BTreeSet::from([captured.sort_key()]),
        };
        let mut deleted = Vec::new();
        let (removed, skipped) =
            delete_captured_registry_targets(&[captured.clone(), vanished], &capture, |targets| {
                deleted = targets;
                Ok((1, 0))
            })
            .expect("delete captured targets");

        assert_eq!(deleted, vec![captured]);
        assert_eq!((removed, skipped), (1, 1));
    }

    #[test]
    fn filter_broken_path_entries_removes_only_selected_present_entries() {
        let original = r#"C:\Tools\Gone;"C:\Tools\Keep";C:\Tools\Gone\"#;
        let gone = candidate(
            "path:0",
            BrokenRefKind::UserPathEntry,
            r"HKCU\Environment\Path",
            r"C:\Tools\Gone",
            r"C:\Tools\Gone",
        );
        let missing = candidate(
            "path:1",
            BrokenRefKind::UserPathEntry,
            r"HKCU\Environment\Path",
            r"C:\Tools\Absent",
            r"C:\Tools\Absent",
        );
        let outcome = filter_broken_path_entries(original, &[&gone, &missing]);
        assert_eq!(outcome.value, r#""C:\Tools\Keep""#);
        assert_eq!(outcome.removed, 1);
        assert_eq!(outcome.skipped, 1);
    }

    #[test]
    fn sandbox_cleanup_filters_user_path_and_records_registry_targets() {
        let temp = tempfile::tempdir().expect("tempdir");
        write_broken_user_path(Some(temp.path()), r"C:\Tools\Gone;C:\Tools\Keep")
            .expect("seed sandbox path");
        let path = candidate(
            "path:0",
            BrokenRefKind::UserPathEntry,
            r"HKCU\Environment\Path",
            r"C:\Tools\Gone",
            r"C:\Tools\Gone",
        );
        let shell = candidate(
            "shell:contoso",
            BrokenRefKind::ShellContextVerb,
            r"HKCU\Software\Classes\*\shell\Contoso\command",
            r#""C:\Program Files\Contoso\gone.exe" "%1""#,
            r"C:\Program Files\Contoso\gone.exe",
        );

        let outcome =
            clean_broken_refs_with_sandbox(&[path, shell], true, Some(temp.path())).expect("clean");
        assert_eq!(outcome.removed, 2);
        assert_eq!(outcome.skipped, 0);
        let backup_id = outcome.backup_id.expect("snapshot id");
        assert!(
            temp.path()
                .join("backups")
                .join(&backup_id)
                .join("broken-refs-backup.json")
                .is_file()
        );
        assert_eq!(
            read_broken_user_path(Some(temp.path()))
                .expect("read")
                .as_deref(),
            Some(r"C:\Tools\Keep")
        );
        let record =
            fs::read_to_string(temp.path().join("broken-refs").join("sandbox-cleanup.txt"))
                .expect("record");
        assert!(record.contains("shell:contoso"));
        assert!(!record.contains("path:0"));
    }

    #[test]
    fn slimming_session_maps_categories_and_mirrors_plan_selection() {
        let candidate =
            |path: &str, category, size_bytes, selected, blocked: Option<&str>| SlimmingCandidate {
                path: path.to_string(),
                category,
                size_bytes,
                selected,
                blocked_reason: blocked.map(str::to_string),
            };
        let plan = SlimmingPlan {
            app_id: "contoso-editor".to_string(),
            app_name: "Contoso Editor".to_string(),
            include_config: true,
            backup_by_default: true,
            items: vec![
                candidate(
                    r"C:\Users\Contoso\AppData\Local\Contoso\Cache",
                    SemanticCategory::CacheOrTemp,
                    2048,
                    true,
                    None,
                ),
                candidate(
                    r"C:\Users\Contoso\AppData\Local\Contoso\logs",
                    SemanticCategory::LogsOrDumps,
                    512,
                    true,
                    None,
                ),
                candidate(
                    r"C:\Users\Contoso\AppData\Roaming\Contoso\config",
                    SemanticCategory::Config,
                    256,
                    true,
                    None,
                ),
                candidate(
                    r"C:\Users\Contoso\AppData\Roaming\Contoso\saves",
                    SemanticCategory::UserDataOrSaves,
                    4096,
                    false,
                    Some("Suspected user data or saves are never selected."),
                ),
            ],
            protected_user_data_skipped: 1,
        };

        let session = slimming_session(&plan);
        let counts = session.preview().counts();
        assert_eq!(counts.safe_to_clean, 2);
        assert_eq!(counts.needs_review, 1);
        assert_eq!(counts.protected, 1);
        let summary = session.summary();
        assert_eq!(summary.selected_count, 3);
        assert_eq!(summary.selected_safe, 2);
        assert_eq!(summary.selected_review, 1);
        assert_eq!(summary.selected_bytes, 2048 + 512 + 256);

        let saves_key = LeftoverTarget::FileSystem(PathBuf::from(
            r"C:\Users\Contoso\AppData\Roaming\Contoso\saves",
        ))
        .sort_key();
        assert!(
            session
                .preview()
                .item(&saves_key)
                .is_some_and(|item| !item.is_selectable())
        );

        let mut without_config = plan.clone();
        without_config.include_config = false;
        without_config.items[2].selected = false;
        let session = slimming_session(&without_config);
        let summary = session.summary();
        assert_eq!(summary.selected_count, 2);
        assert_eq!(summary.selected_safe, 2);
        assert_eq!(summary.selected_review, 0);
        assert_eq!(summary.selected_bytes, 2048 + 512);
    }
}
