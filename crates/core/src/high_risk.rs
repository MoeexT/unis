//! Tiered high-risk removal policy and broken-entry detection.
//!
//! Structural Windows roots and reparse-point traversal are unconditionally forbidden
//! (`RiskTier::HardForbidden`). Non-allow-listed paths, system components, locking-process
//! termination, and AppX removal are unlockable behind explicit Settings switches and
//! prominent danger confirmations (`RiskTier::HighRiskOptIn`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    AppSource, HighRiskSettings, InstallScope, InstalledApp, LeftoverTarget, NormalizedPath,
    RegistryHive, RegistryKeyRef, RegistryView, SystemLocations, UNINSTALL_REGISTRY_PATH,
};

/// Why an installed-application entry appears broken or orphaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokenEntryReason {
    MissingUninstaller,
    MissingInstallLocation,
    BothMissing,
}

/// Risk tier for a target or operation under the tiered safety model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    /// Standard allow-listed operation; normal confirmation applies.
    Standard,
    /// Requires explicit opt-in in Settings plus a prominent danger warning and confirmation.
    HighRiskOptIn,
    /// Unconditionally forbidden regardless of user settings (OS roots, reparse points).
    HardForbidden,
}

/// Result of inspecting an installed application for broken-entry clues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenEntryStatus {
    pub app_id: String,
    pub reason: BrokenEntryReason,
    pub missing_uninstaller_path: Option<String>,
    pub missing_install_location: Option<String>,
}

/// Guarded force-removal candidate produced when a vendor uninstaller is broken or absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForceRemovalItem {
    pub target: LeftoverTarget,
    pub tier: RiskTier,
    pub reason: String,
    /// High-risk items are never pre-selected by default.
    pub preselected: bool,
}

/// Guarded force-removal plan for a broken entry or unlocked system component.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForceRemovalPlan {
    pub app_id: String,
    pub app_name: String,
    pub is_system_component: bool,
    pub allowed_by_settings: bool,
    pub items: Vec<ForceRemovalItem>,
}

/// Detect whether an installed application's uninstaller executable or install directory is missing.
pub fn detect_broken_entry(
    app: &InstalledApp,
    uninstaller_exists: Option<bool>,
    install_location_exists: Option<bool>,
) -> Option<BrokenEntryStatus> {
    if matches!(app.source, AppSource::Appx { .. } | AppSource::Msi { .. }) {
        return None;
    }
    let missing_uninst = uninstaller_exists == Some(false);
    let missing_loc = install_location_exists == Some(false);
    let reason = match (missing_uninst, missing_loc) {
        (true, true) => BrokenEntryReason::BothMissing,
        (true, false) => BrokenEntryReason::MissingUninstaller,
        (false, true) => BrokenEntryReason::MissingInstallLocation,
        (false, false) => return None,
    };
    Some(BrokenEntryStatus {
        app_id: app.id.clone(),
        reason,
        missing_uninstaller_path: missing_uninst
            .then(|| app.uninstall_string.clone())
            .flatten(),
        missing_install_location: missing_loc
            .then(|| {
                app.install_location
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .flatten(),
    })
}

/// Return true if `path` is a structural Windows root that MUST NEVER be deleted under any setting.
pub fn is_hard_forbidden_path(path: &Path, locations: &SystemLocations) -> bool {
    let Ok(norm) = NormalizedPath::parse(path) else {
        return true;
    };
    let lower = norm.as_str().to_ascii_lowercase();
    // Drive roots like `c:\` or `d:\`
    if lower.len() <= 3 && lower.ends_with(":\\") {
        return true;
    }
    if let Some(win_dir) = locations.windows_dir.as_deref()
        && let Ok(root_norm) = NormalizedPath::parse(win_dir)
    {
        let root_lower = root_norm.as_str().to_ascii_lowercase();
        if lower == root_lower || lower.starts_with(&format!("{root_lower}\\")) {
            return true;
        }
    }
    let local_low = locations
        .user_profile
        .as_deref()
        .map(|p| p.join("AppData").join("LocalLow"));
    let exact_forbidden_roots = [
        locations.program_files.as_deref(),
        locations.program_files_x86.as_deref(),
        locations.program_data.as_deref(),
        locations.user_profile.as_deref(),
        locations.roaming_app_data.as_deref(),
        locations.local_app_data.as_deref(),
        local_low.as_deref(),
        locations.documents.as_deref(),
        locations.desktop.as_deref(),
        locations.downloads.as_deref(),
    ];
    for root in exact_forbidden_roots.into_iter().flatten() {
        if let Ok(root_norm) = NormalizedPath::parse(root)
            && lower == root_norm.as_str().to_ascii_lowercase()
        {
            return true;
        }
    }
    false
}

/// Classify a filesystem path under the tiered safety model.
pub fn classify_path_risk(
    path: &Path,
    is_reparse_point: bool,
    locations: &SystemLocations,
    policy: &HighRiskSettings,
) -> RiskTier {
    if is_reparse_point || is_hard_forbidden_path(path, locations) {
        return RiskTier::HardForbidden;
    }
    let Ok(norm) = NormalizedPath::parse(path) else {
        return RiskTier::HardForbidden;
    };
    let lower = norm.as_str().to_ascii_lowercase();
    let local_low = locations
        .user_profile
        .as_deref()
        .map(|p| p.join("AppData").join("LocalLow"));
    let allow_roots = [
        locations.program_files.as_deref(),
        locations.program_files_x86.as_deref(),
        locations.program_data.as_deref(),
        locations.roaming_app_data.as_deref(),
        locations.local_app_data.as_deref(),
        local_low.as_deref(),
    ];
    for root in allow_roots.into_iter().flatten() {
        if let Ok(root_norm) = NormalizedPath::parse(root) {
            let prefix = format!("{}\\", root_norm.as_str().to_ascii_lowercase());
            if lower.starts_with(&prefix) {
                return RiskTier::Standard;
            }
        }
    }
    if policy.allow_non_allowlisted_paths {
        RiskTier::HighRiskOptIn
    } else {
        RiskTier::HardForbidden
    }
}

/// Build a guarded force-removal plan for an app whose uninstaller is missing/broken or unlocked.
pub fn build_force_removal_plan(
    app: &InstalledApp,
    locations: &SystemLocations,
    policy: &HighRiskSettings,
) -> ForceRemovalPlan {
    let allowed_by_settings = !app.system_component || policy.allow_system_components;
    let mut items = Vec::new();

    let reg_ref = match &app.source {
        AppSource::Registry { hive, view, key } => Some(RegistryKeyRef::new(
            *hive,
            *view,
            format!(r"{UNINSTALL_REGISTRY_PATH}\{key}"),
        )),
        AppSource::Msi { product_code } => {
            let hive = match app.install_scope {
                InstallScope::CurrentUser => RegistryHive::CurrentUser,
                InstallScope::Machine => RegistryHive::LocalMachine,
            };
            Some(RegistryKeyRef::new(
                hive,
                RegistryView::Registry64,
                format!(r"{UNINSTALL_REGISTRY_PATH}\{product_code}"),
            ))
        }
        AppSource::Appx { .. } => None,
    };
    if let Some(reg_key) = reg_ref {
        items.push(ForceRemovalItem {
            target: LeftoverTarget::RegistryKey(reg_key),
            tier: if app.system_component {
                RiskTier::HighRiskOptIn
            } else {
                RiskTier::Standard
            },
            reason: "Uninstall registration entry".to_string(),
            preselected: !app.system_component,
        });
    }

    if let Some(install_dir) = &app.install_location {
        let tier = classify_path_risk(install_dir, false, locations, policy);
        let reason = match tier {
            RiskTier::Standard => "Recorded install folder inside allow-listed root".to_string(),
            RiskTier::HighRiskOptIn => {
                "Custom install folder outside default allow-list (high-risk opt-in)".to_string()
            }
            RiskTier::HardForbidden => {
                "Protected Windows or root path (unconditionally blocked)".to_string()
            }
        };
        items.push(ForceRemovalItem {
            target: LeftoverTarget::FileSystem(install_dir.clone()),
            tier,
            reason,
            preselected: false,
        });
    }

    ForceRemovalPlan {
        app_id: app.id.clone(),
        app_name: app.name.clone(),
        is_system_component: app.system_component,
        allowed_by_settings,
        items,
    }
}

/// Impact preview evaluated before any in-app AppX/MSIX removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppxRemovalImpact {
    pub full_name: String,
    pub family_name: String,
    pub display_name: String,
    pub is_system: bool,
    pub removes_app_data_by_default: bool,
    pub per_user_scope: bool,
    pub tier: RiskTier,
    pub allowed_by_settings: bool,
}

/// Evaluate whether an AppX/MSIX package can be removed in-app under current high-risk settings.
pub fn evaluate_appx_removal(
    pkg: &crate::AppxPackage,
    policy: &HighRiskSettings,
) -> AppxRemovalImpact {
    let blocked_structural = pkg.is_framework || pkg.is_resource_package;
    let tier = if blocked_structural {
        RiskTier::HardForbidden
    } else {
        RiskTier::HighRiskOptIn
    };
    let allowed = !blocked_structural
        && policy.allow_appx_removal
        && (!pkg.is_system || policy.allow_system_components);
    AppxRemovalImpact {
        full_name: pkg.full_name.clone(),
        family_name: pkg.family_name.clone(),
        display_name: if pkg.display_name.is_empty() {
            pkg.name.clone()
        } else {
            pkg.display_name.clone()
        },
        is_system: pkg.is_system,
        removes_app_data_by_default: true,
        per_user_scope: true,
        tier,
        allowed_by_settings: allowed,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{InstallScope, RegistryHive, RegistryView};

    fn test_locations() -> SystemLocations {
        SystemLocations {
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            user_profile: Some(PathBuf::from(r"C:\Users\Contoso")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Roaming")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            ..SystemLocations::default()
        }
    }

    #[test]
    fn structural_roots_and_reparse_points_stay_hard_forbidden_even_when_high_risk_enabled() {
        let loc = test_locations();
        let all_unlocked = HighRiskSettings {
            allow_system_components: true,
            allow_non_allowlisted_paths: true,
            allow_process_termination: true,
            allow_appx_removal: true,
        };
        for forbidden in [
            r"C:\",
            r"C:\Windows",
            r"C:\Windows\System32\drivers",
            r"C:\Program Files",
            r"C:\Users\Contoso",
            r"C:\Users\Contoso\AppData\Roaming",
        ] {
            assert_eq!(
                classify_path_risk(Path::new(forbidden), false, &loc, &all_unlocked),
                RiskTier::HardForbidden,
                "{forbidden} must stay unconditionally forbidden"
            );
        }
        assert_eq!(
            classify_path_risk(
                Path::new(r"C:\Program Files\Contoso"),
                true,
                &loc,
                &all_unlocked
            ),
            RiskTier::HardForbidden,
            "reparse points must remain forbidden"
        );
    }

    #[test]
    fn non_allowlisted_custom_path_unlocks_only_with_high_risk_opt_in() {
        let loc = test_locations();
        let custom = Path::new(r"D:\MyGames\ContosoQuest");
        assert_eq!(
            classify_path_risk(custom, false, &loc, &HighRiskSettings::default()),
            RiskTier::HardForbidden
        );
        let unlocked = HighRiskSettings {
            allow_non_allowlisted_paths: true,
            ..HighRiskSettings::default()
        };
        assert_eq!(
            classify_path_risk(custom, false, &loc, &unlocked),
            RiskTier::HighRiskOptIn
        );
    }

    #[test]
    fn broken_entry_detection_and_force_plan_respect_system_component_switch() {
        let loc = test_locations();
        let app = InstalledApp {
            id: "registry:hklm:64:ContosoSys".to_string(),
            name: "Contoso System Driver".to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: Some(PathBuf::from(r"D:\CustomTools\ContosoSys")),
            display_icon: None,
            uninstall_string: Some(r"D:\CustomTools\ContosoSys\uninst.exe".to_string()),
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: "ContosoSys".to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: true,
            is_update: false,
        };
        let broken = detect_broken_entry(&app, Some(false), Some(false)).expect("broken");
        assert_eq!(broken.reason, BrokenEntryReason::BothMissing);

        let locked_plan = build_force_removal_plan(&app, &loc, &HighRiskSettings::default());
        assert!(!locked_plan.allowed_by_settings);

        let unlocked = HighRiskSettings {
            allow_system_components: true,
            allow_non_allowlisted_paths: true,
            ..HighRiskSettings::default()
        };
        let plan = build_force_removal_plan(&app, &loc, &unlocked);
        assert!(plan.allowed_by_settings);
        assert!(plan.items.iter().all(|item| !item.preselected));
    }
}
