//! M8 application use cases: high-risk force removal, verified AppX removal,
//! locked-file process control & reboot delete, installer fingerprinting, rich app
//! enrichment, true disk footprint, ecosystem discovery, and custom leftover rules.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use unis_core::{
    AppEnrichment, AppSource, AppxRemovalImpact, AuthenticodeStatus, CustomRulesFile,
    DiskFootprintBreakdown, ForceRemovalPlan, HighRiskSettings, InstalledApp,
    PlannedUninstallCommand, RemovalState, SilentHint, UninstallMode, UninstallPlan,
    UninstallReceipt, UninstallVerification, build_force_removal_plan, detect_broken_entry,
    evaluate_appx_removal, parse_custom_rules_json, parse_uninstall_string,
    verify_inferred_silent_args,
};
use unis_platform::{
    AppxPackageRemover, AppxPackageSource, EcosystemApp, ProcessSecurityInfo, SizeLimits,
    WindowsAppxPackages, calculate_app_footprint, current_system_locations,
    discover_all_ecosystem_apps, fingerprint_installer_file, inspect_process_security,
    read_uninstall_extra_metadata, schedule_delete_on_reboot, terminate_locking_process,
    verify_authenticode_signature,
};

use crate::AppError;

/// Load optional user-editable leftover rules from the configured path or `%APPDATA%\unis\rules.json`.
pub fn load_custom_rules(custom_path: Option<&str>) -> Option<CustomRulesFile> {
    let path = resolve_custom_rules_path(custom_path)?;
    let raw = fs::read_to_string(path).ok()?;
    parse_custom_rules_json(&raw).ok()
}

/// Resolve the path to the custom rules JSON file.
pub fn resolve_custom_rules_path(custom_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(raw));
    }
    if let Some(sandbox) = std::env::var_os("UNIS_SANDBOX_ROOT").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(sandbox).join("rules.json"));
    }
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("unis").join("rules.json"))
}

/// Build a guarded force-removal plan for a broken entry or unlocked system component.
pub fn plan_force_removal(app: &InstalledApp, policy: &HighRiskSettings) -> ForceRemovalPlan {
    let locations = current_system_locations();
    build_force_removal_plan(app, &locations, policy)
}

/// Extract the executable path from an app's `UninstallString` if it points to a local EXE.
pub fn uninstaller_executable_path(app: &InstalledApp) -> Option<PathBuf> {
    let raw = app.uninstall_string.as_deref()?;
    match parse_uninstall_string(raw)? {
        unis_core::UninstallCommand::Exe { program, .. } => Some(PathBuf::from(program)),
        unis_core::UninstallCommand::Msi { .. } => None,
    }
}

/// Read-only enrichment for one installed app: `ModifyPath`/`URLInfoAbout`/`HelpLink`,
/// Authenticode signature status, broken-entry status, inferred silent hint, and optional disk footprint.
pub fn enrich_app(
    app: &InstalledApp,
    compute_footprint: bool,
    cancel: &AtomicBool,
) -> AppEnrichment {
    let mut enrichment = AppEnrichment {
        app_id: app.id.clone(),
        ..AppEnrichment::default()
    };

    if let AppSource::Registry { hive, view, key } = &app.source {
        let extra = read_uninstall_extra_metadata(*hive, *view, key);
        enrichment.modify_path = extra.modify_path;
        enrichment.url_info_about = extra.url_info_about;
        enrichment.help_link = extra.help_link;
        enrichment.no_modify = extra.no_modify;
        enrichment.no_remove = extra.no_remove;
    }

    let uninst_exe = uninstaller_executable_path(app);
    let uninst_exists = uninst_exe.as_deref().map(Path::is_file);
    let loc_exists = app.install_location.as_deref().map(Path::exists);
    enrichment.broken = detect_broken_entry(app, uninst_exists, loc_exists);

    if let Some(exe) = uninst_exe.as_deref().filter(|p| p.is_file()) {
        enrichment.signature_status = verify_authenticode_signature(exe);
        if app.quiet_uninstall_string.is_none() {
            enrichment.silent_hint = fingerprint_installer_file(exe);
        }
    } else {
        enrichment.signature_status = AuthenticodeStatus::Unknown;
    }

    if compute_footprint {
        let associated = associated_appdata_hints(app);
        enrichment.footprint = Some(calculate_app_footprint(
            app.install_location.as_deref(),
            &associated,
            cancel,
            SizeLimits::default(),
        ));
    }

    enrichment
}

fn associated_appdata_hints(app: &InstalledApp) -> Vec<PathBuf> {
    let locations = current_system_locations();
    let mut paths = Vec::new();
    let clean_name = app.name.trim();
    if clean_name.len() < 3 {
        return paths;
    }
    for root in [
        locations.roaming_app_data.as_deref(),
        locations.local_app_data.as_deref(),
        locations.program_data.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let candidate = root.join(clean_name);
        if candidate.is_dir() {
            paths.push(candidate);
        }
    }
    paths
}

/// Build an opt-in inferred silent uninstall plan after re-verifying the installer fingerprint
/// and confirming the silent arguments match the strict engine allow-list.
pub fn plan_inferred_silent_uninstall(
    app: &InstalledApp,
    hint: &SilentHint,
) -> Result<UninstallPlan, AppError> {
    let Some(exe) = uninstaller_executable_path(app) else {
        return Err(AppError::Plan(unis_core::PlanError::NoUninstallCommand));
    };
    let Some(verified) = fingerprint_installer_file(&exe) else {
        return Err(AppError::Plan(
            unis_core::PlanError::SilentUninstallUnsupported,
        ));
    };
    if verified.engine != hint.engine || !verify_inferred_silent_args(verified.engine, &hint.args) {
        return Err(AppError::Plan(
            unis_core::PlanError::SilentUninstallUnsupported,
        ));
    }
    let requires_elevation = app.install_scope == unis_core::InstallScope::Machine;
    Ok(UninstallPlan {
        app_id: app.id.clone(),
        app_name: app.name.clone(),
        mode: UninstallMode::Silent,
        requires_elevation,
        command: PlannedUninstallCommand::Exe {
            program: exe.to_string_lossy().into_owned(),
            args: verified.args,
        },
    })
}

/// Compute the true disk footprint breakdown for one app (read-only, cancellable).
pub fn compute_app_footprint(app: &InstalledApp, cancel: &AtomicBool) -> DiskFootprintBreakdown {
    let associated = associated_appdata_hints(app);
    calculate_app_footprint(
        app.install_location.as_deref(),
        &associated,
        cancel,
        SizeLimits::default(),
    )
}

/// Inspect a locking process's privilege and protection status read-only.
pub fn inspect_locking_process(pid: u32) -> ProcessSecurityInfo {
    inspect_process_security(pid)
}

/// Terminate a user-confirmed locking process only when high-risk process termination is unlocked.
pub fn terminate_locking_process_checked(
    pid: u32,
    expected_start_time_ticks: u64,
    policy: &HighRiskSettings,
) -> Result<(), AppError> {
    if !policy.allow_process_termination {
        return Err(AppError::ElevationRejected);
    }
    Ok(terminate_locking_process(pid, expected_start_time_ticks)?)
}

/// Schedule a locked file for deletion on next reboot (`MoveFileExW`).
pub fn schedule_delete_on_reboot_checked(path: &Path) -> Result<(), AppError> {
    let locations = current_system_locations();
    Ok(schedule_delete_on_reboot(path, &locations)?)
}

/// Evaluate removal impact for an AppX/MSIX package by re-enumerating current-user packages.
pub fn evaluate_appx_removal_with(
    source: &dyn AppxPackageSource,
    full_name: &str,
    policy: &HighRiskSettings,
) -> Result<AppxRemovalImpact, AppError> {
    let packages = source.read_appx_packages()?;
    let pkg = packages
        .iter()
        .find(|p| p.full_name.eq_ignore_ascii_case(full_name))
        .ok_or_else(|| AppError::TargetNotFound(full_name.to_string()))?;
    Ok(evaluate_appx_removal(pkg, policy))
}

/// Remove a verified current-user AppX/MSIX package and re-enumerate to confirm removal.
pub fn remove_appx_package_verified_with(
    source: &dyn AppxPackageSource,
    remover: &dyn AppxPackageRemover,
    full_name: &str,
    policy: &HighRiskSettings,
) -> Result<UninstallReceipt, AppError> {
    let impact = evaluate_appx_removal_with(source, full_name, policy)?;
    if !impact.allowed_by_settings {
        return Err(AppError::ElevationRejected);
    }
    remover.remove_appx_package(&impact.full_name)?;

    // Post-removal verification by re-enumeration.
    let still_present = source.read_appx_packages().ok().map(|pkgs| {
        pkgs.iter()
            .any(|p| p.full_name.eq_ignore_ascii_case(&impact.full_name))
    });
    let state = match still_present {
        Some(false) => RemovalState::ConfirmedRemoved,
        Some(true) => RemovalState::StillPresent,
        None => RemovalState::Unknown,
    };
    Ok(UninstallReceipt {
        app_id: format!("appx:{}", impact.family_name),
        app_name: impact.display_name,
        install_location: None,
        outcome: unis_core::ExitOutcome::Success,
        exit_code: Some(0),
        elevated: false,
        process_left_running: false,
        verification: UninstallVerification {
            state,
            registration_present: still_present,
            installation_present: None,
        },
        cleanup: unis_core::CleanupReceipt::default(),
        irreversible_changes: vec![unis_core::IrreversibleChange::VendorUninstaller],
    })
}

/// System wrapper removing an AppX/MSIX package via `WindowsAppxPackages`.
pub fn remove_appx_package_verified(
    full_name: &str,
    policy: &HighRiskSettings,
) -> Result<UninstallReceipt, AppError> {
    let system = WindowsAppxPackages;
    remove_appx_package_verified_with(&system, &system, full_name, policy)
}

/// Launch an app's `ModifyPath` command if present (interactive vendor repair/modify).
pub fn launch_modify_command(modify_path: &str) -> Result<(), AppError> {
    let Some(parsed) = parse_uninstall_string(modify_path) else {
        return Err(AppError::Plan(unis_core::PlanError::NoUninstallCommand));
    };
    let (program, args) = match parsed {
        unis_core::UninstallCommand::Exe { program, args } => (program, args),
        unis_core::UninstallCommand::Msi {
            target: Some(code), ..
        } => ("msiexec.exe".to_string(), vec!["/I".to_string(), code]),
        unis_core::UninstallCommand::Msi { target: None, .. } => {
            return Err(AppError::Plan(unis_core::PlanError::NoUninstallCommand));
        }
    };
    if std::env::var_os("UNIS_SANDBOX_ROOT").is_some() {
        return Ok(());
    }
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|err| {
            AppError::Platform(unis_platform::PlatformError::ProcessLaunch {
                code: err.raw_os_error().unwrap_or(1) as u32,
            })
        })
}

/// Bounded read-only discovery of Scoop / WinGet Portable / Steam / Epic apps.
pub fn discover_ecosystem_apps() -> Vec<EcosystemApp> {
    let locations = current_system_locations();
    discover_all_ecosystem_apps(&locations)
}

#[cfg(test)]
mod tests {
    use parking_lot::Mutex;
    use unis_core::AppxPackage;

    use super::*;

    struct FakeAppx {
        packages: Mutex<Vec<AppxPackage>>,
    }

    impl AppxPackageSource for FakeAppx {
        fn read_appx_packages(&self) -> Result<Vec<AppxPackage>, unis_platform::PlatformError> {
            Ok(self.packages.lock().clone())
        }
    }

    impl AppxPackageRemover for FakeAppx {
        fn remove_appx_package(&self, full_name: &str) -> Result<(), unis_platform::PlatformError> {
            self.packages
                .lock()
                .retain(|p| !p.full_name.eq_ignore_ascii_case(full_name));
            Ok(())
        }
    }

    #[test]
    fn appx_removal_requires_opt_in_and_verifies_by_re_enumeration() {
        let pkg = AppxPackage {
            name: "Contoso.Notes".to_string(),
            display_name: "Contoso Notes".to_string(),
            publisher: "Contoso".to_string(),
            publisher_id: "abc".to_string(),
            version: "1.0.0.0".to_string(),
            family_name: "Contoso.Notes_abc".to_string(),
            full_name: "Contoso.Notes_1.0.0.0_x64__abc".to_string(),
            is_framework: false,
            is_resource_package: false,
            is_bundle: false,
            is_system: false,
        };
        let fake = FakeAppx {
            packages: Mutex::new(vec![pkg.clone()]),
        };

        // Blocked by default when allow_appx_removal is false.
        assert!(
            remove_appx_package_verified_with(
                &fake,
                &fake,
                &pkg.full_name,
                &HighRiskSettings::default()
            )
            .is_err()
        );

        // Allowed when opt-in is enabled and verified removed via re-enumeration.
        let unlocked = HighRiskSettings {
            allow_appx_removal: true,
            ..HighRiskSettings::default()
        };
        let receipt = remove_appx_package_verified_with(&fake, &fake, &pkg.full_name, &unlocked)
            .expect("removed");
        assert_eq!(receipt.verification.state, RemovalState::ConfirmedRemoved);
        assert_eq!(receipt.verification.registration_present, Some(false));
    }

    #[test]
    fn inferred_silent_plan_re_verifies_pe_fingerprint_and_blocks_tampered_args() {
        let temp = tempfile::tempdir().expect("tempdir");
        let exe = temp.path().join("unins000.exe");
        let mut bytes = vec![0u8; 2048];
        bytes.extend_from_slice(b"Inno Setup Setup Data");
        fs::write(&exe, bytes).expect("write");

        let app = InstalledApp {
            id: "registry:hkcu:64:Contoso".to_string(),
            name: "Contoso".to_string(),
            version: None,
            publisher: None,
            install_location: Some(temp.path().to_path_buf()),
            display_icon: None,
            uninstall_string: Some(format!("\"{}\"", exe.display())),
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: unis_core::RegistryHive::CurrentUser,
                view: unis_core::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: unis_core::InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        };
        let hint = fingerprint_installer_file(&exe).expect("hint");
        let plan = plan_inferred_silent_uninstall(&app, &hint).expect("verified plan");
        assert_eq!(plan.mode, UninstallMode::Silent);

        // Tampered args must be rejected even if engine matches.
        let mut tampered = hint;
        tampered.args.push("/BADARG".to_string());
        assert!(plan_inferred_silent_uninstall(&app, &tampered).is_err());
    }
}
