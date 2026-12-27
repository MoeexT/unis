//! M12 post-1.0 cleanup intelligence use cases: 404 broken-reference sweeper,
//! in-place cache slimming & config reset, user-registered portable app directories,
//! and static shared-runtime advisor.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use unis_core::{
    BrokenRefBackupSnapshot, BrokenRefSweepReport, InstalledApp, PortableAppEntry, RuntimeAdvisory,
    SlimmingPlan, UiSettings, build_slimming_plan, validate_portable_root_registration,
};
use unis_platform::{
    SizeLimits, analyze_installed_runtimes, calculate_directory_size, default_backup_root,
    discover_portable_apps as platform_discover_portable_apps, save_broken_ref_backup,
    scan_broken_references,
};

use crate::AppError;

/// Scan the PC read-only for dead `PATH`, Shell verb, URL protocol, and optional Firewall refs.
pub fn scan_broken_refs(include_firewall: bool, skip_offline_drives: bool) -> BrokenRefSweepReport {
    scan_broken_references(include_firewall, skip_offline_drives)
}

/// Create a quarantine backup snapshot of actionable broken references before sweeping.
pub fn backup_broken_refs(
    report: &BrokenRefSweepReport,
) -> Result<BrokenRefBackupSnapshot, AppError> {
    let root = default_backup_root().ok_or(unis_platform::PlatformError::BackupRootUnavailable)?;
    let actionable: Vec<_> = report
        .broken
        .iter()
        .filter(|c| c.actionable)
        .cloned()
        .collect();
    save_broken_ref_backup(&root, &actionable).map_err(AppError::from)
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
