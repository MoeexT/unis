//! Bounded static shared-runtime advisor scanning PE import tables, `.runtimeconfig.json`,
//! and Windows `SharedDLLs` reference counts across discovered applications.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use unis_core::{
    InstalledApp, RuntimeAdvisory, RuntimeFamily, build_runtime_advisories, classify_imported_dll,
    classify_installed_runtime_name, parse_pe_imported_dlls, parse_runtimeconfig_json,
};

use crate::PlatformError;

const MAX_PE_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FILES_PER_APP: usize = 96;
const MAX_SCAN_DEPTH: usize = 3;

/// Progress reported while a shared-runtime analysis runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeAnalysisProgress {
    pub completed: usize,
    pub total: usize,
    pub current_app: Option<String>,
    pub files_scanned: usize,
}

/// Observer polled and notified while a shared-runtime analysis runs.
pub trait RuntimeAnalysisObserver {
    fn progress(&mut self, _progress: RuntimeAnalysisProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by callers that do not need progress or cancellation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopRuntimeAnalysisObserver;

impl RuntimeAnalysisObserver for NoopRuntimeAnalysisObserver {}

/// Run a bounded static runtime dependency analysis across `apps`.
/// Unreferenced runtimes are explicitly labeled with [`unis_core::RUNTIME_STATIC_DISCLAIMER`]
/// and NEVER auto-selected.
pub fn analyze_installed_runtimes(apps: &[InstalledApp]) -> Vec<RuntimeAdvisory> {
    analyze_installed_runtimes_observed(apps, &mut NoopRuntimeAnalysisObserver).unwrap_or_default()
}

/// Run the bounded static runtime analysis while reporting progress and accepting cancellation.
pub fn analyze_installed_runtimes_observed(
    apps: &[InstalledApp],
    observer: &mut dyn RuntimeAnalysisObserver,
) -> Result<Vec<RuntimeAdvisory>, PlatformError> {
    let total = apps.len();
    let mut installed_runtimes = Vec::new();
    let mut app_references: BTreeMap<RuntimeFamily, Vec<String>> = BTreeMap::new();
    let mut files_scanned = 0usize;
    let mut progress = RuntimeAnalysisProgress {
        completed: 0,
        total,
        current_app: apps.first().map(|app| app.name.clone()),
        files_scanned,
    };
    observer.progress(progress.clone());

    for (index, app) in apps.iter().enumerate() {
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        progress.completed = index;
        progress.current_app = Some(app.name.clone());
        observer.progress(progress.clone());

        if let Some(family) = classify_installed_runtime_name(&app.name) {
            installed_runtimes.push((app.id.clone(), app.name.clone(), family, None));
        } else if let Some(install_dir) = app.install_location.as_deref()
            && install_dir.is_dir()
        {
            let mut families = BTreeSet::new();
            let mut budget = MAX_FILES_PER_APP;
            scan_folder_recursive(install_dir, 0, &mut budget, &mut families, observer)?;
            files_scanned += MAX_FILES_PER_APP - budget;
            for family in families {
                app_references
                    .entry(family)
                    .or_default()
                    .push(app.name.clone());
            }
        }

        progress.completed = index + 1;
        progress.files_scanned = files_scanned;
        observer.progress(progress.clone());
    }

    Ok(build_runtime_advisories(
        &installed_runtimes,
        &app_references,
    ))
}

/// Inspect up to `MAX_FILES_PER_APP` executables/configs under `dir` read-only
/// for static runtime refs, bounded to `MAX_SCAN_DEPTH` directory levels.
///
/// Many installers keep their real binaries in `bin`, `app`, or versioned
/// subdirectories, so scanning only the top level misses references and makes
/// a runtime look unused. Reparse points are skipped so the walk never leaves
/// the install directory, and the shared file budget bounds I/O.
pub fn scan_app_folder_for_runtime_refs(dir: &Path) -> BTreeSet<RuntimeFamily> {
    let mut found = BTreeSet::new();
    let mut budget = MAX_FILES_PER_APP;
    let _ = scan_folder_recursive(
        dir,
        0,
        &mut budget,
        &mut found,
        &mut NoopRuntimeAnalysisObserver,
    );
    found
}

fn scan_folder_recursive(
    dir: &Path,
    depth: usize,
    budget: &mut usize,
    found: &mut BTreeSet<RuntimeFamily>,
    observer: &mut dyn RuntimeAnalysisObserver,
) -> Result<(), PlatformError> {
    if *budget == 0 {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut subdirectories = Vec::new();
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            if depth + 1 < MAX_SCAN_DEPTH {
                subdirectories.push(path);
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.ends_with(".runtimeconfig.json") {
            *budget = budget.saturating_sub(1);
            if let Ok(raw) = fs::read_to_string(&path) {
                for fam in parse_runtimeconfig_json(&raw) {
                    found.insert(fam);
                }
            }
        } else if name.ends_with(".exe") || name.ends_with(".dll") {
            *budget = budget.saturating_sub(1);
            if let Ok(file) = File::open(&path) {
                let mut bytes = Vec::new();
                if file.take(MAX_PE_SCAN_BYTES).read_to_end(&mut bytes).is_ok() {
                    for dll in parse_pe_imported_dlls(&bytes) {
                        if let Some(fam) = classify_imported_dll(&dll) {
                            found.insert(fam);
                        }
                    }
                }
            }
        }
    }
    for subdirectory in subdirectories {
        if *budget == 0 {
            break;
        }
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        scan_folder_recursive(&subdirectory, depth + 1, budget, found, observer)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use unis_core::{AppSource, InstallScope, RegistryHive, RegistryView, RuntimeAdvisoryStatus};

    use super::*;

    #[test]
    fn analyzes_runtimeconfig_and_marks_unused_runtime_without_autoselect() {
        let temp = tempfile::tempdir().expect("tempdir");
        let app_dir = temp.path().join("ContosoDotNetApp");
        fs::create_dir_all(&app_dir).expect("mkdir");
        fs::write(
            app_dir.join("Contoso.runtimeconfig.json"),
            r#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}"#,
        )
        .expect("write runtimeconfig");

        let apps = vec![
            InstalledApp {
                id: "app:contoso".to_string(),
                name: "Contoso App".to_string(),
                version: None,
                publisher: Some("Contoso".to_string()),
                install_location: Some(app_dir),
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
            },
            InstalledApp {
                id: "rt:dotnet".to_string(),
                name: "Microsoft Windows Desktop Runtime - 8.0.0 (.NET)".to_string(),
                version: Some("8.0.0".to_string()),
                publisher: Some("Microsoft".to_string()),
                install_location: None,
                display_icon: None,
                uninstall_string: None,
                quiet_uninstall_string: None,
                estimated_size_kb: None,
                install_date: None,
                source: AppSource::Registry {
                    hive: RegistryHive::LocalMachine,
                    view: RegistryView::Registry64,
                    key: "DotNet8".to_string(),
                },
                install_scope: InstallScope::Machine,
                system_component: false,
                is_update: false,
            },
            InstalledApp {
                id: "rt:vc2013".to_string(),
                name: "Microsoft Visual C++ 2013 Redistributable (x64)".to_string(),
                version: Some("12.0".to_string()),
                publisher: Some("Microsoft".to_string()),
                install_location: None,
                display_icon: None,
                uninstall_string: None,
                quiet_uninstall_string: None,
                estimated_size_kb: None,
                install_date: None,
                source: AppSource::Registry {
                    hive: RegistryHive::LocalMachine,
                    view: RegistryView::Registry64,
                    key: "VC2013".to_string(),
                },
                install_scope: InstallScope::Machine,
                system_component: false,
                is_update: false,
            },
        ];

        let advisories = analyze_installed_runtimes(&apps);
        assert_eq!(advisories.len(), 2);
        let dotnet = advisories.iter().find(|a| a.app_id == "rt:dotnet").unwrap();
        assert_eq!(dotnet.status, RuntimeAdvisoryStatus::ReferencedByApps);
        assert_eq!(dotnet.referencing_apps, vec!["Contoso App".to_string()]);
        assert!(!dotnet.auto_selected);

        let vc = advisories.iter().find(|a| a.app_id == "rt:vc2013").unwrap();
        assert_eq!(vc.status, RuntimeAdvisoryStatus::NoStaticReferenceFound);
        assert!(!vc.auto_selected);
    }

    #[test]
    fn scans_nested_folders_within_depth_and_file_bounds() {
        let temp = tempfile::tempdir().expect("tempdir");
        let app_dir = temp.path().join("ContosoApp");
        let nested = app_dir.join("bin").join("x64");
        fs::create_dir_all(&nested).expect("mkdir");
        fs::write(
            nested.join("Contoso.runtimeconfig.json"),
            r#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}"#,
        )
        .expect("write runtimeconfig");
        assert!(
            scan_app_folder_for_runtime_refs(&app_dir).contains(&RuntimeFamily::DotNetModern),
            "nested runtimeconfig files are found"
        );

        let deep_only = temp.path().join("DeepOnly");
        fs::create_dir_all(deep_only.join("a").join("b").join("c")).expect("mkdir deep only");
        fs::write(
            deep_only
                .join("a")
                .join("b")
                .join("c")
                .join("Contoso.runtimeconfig.json"),
            r#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}"#,
        )
        .expect("write deep runtimeconfig");
        assert!(
            scan_app_folder_for_runtime_refs(&deep_only).is_empty(),
            "the bounded depth keeps the walk from descending indefinitely"
        );
    }

    #[derive(Default)]
    struct RecordingRuntimeObserver {
        progress: Vec<RuntimeAnalysisProgress>,
        cancel: bool,
    }

    impl RuntimeAnalysisObserver for RecordingRuntimeObserver {
        fn progress(&mut self, progress: RuntimeAnalysisProgress) {
            self.progress.push(progress);
        }

        fn should_cancel(&self) -> bool {
            self.cancel
        }
    }

    fn test_app(id: &str, name: &str, install_location: Option<&Path>) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: Some("Contoso".to_string()),
            install_location: install_location.map(Path::to_path_buf),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        }
    }

    #[test]
    fn runtime_analysis_reports_progress_and_stops_when_cancelled() {
        let temp = tempfile::tempdir().expect("tempdir");
        let app_dir = temp.path().join("ContosoApp");
        fs::create_dir_all(&app_dir).expect("mkdir");
        fs::write(
            app_dir.join("Contoso.runtimeconfig.json"),
            r#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}"#,
        )
        .expect("write runtimeconfig");
        let apps = vec![
            test_app("app:contoso", "Contoso App", Some(&app_dir)),
            test_app(
                "rt:dotnet",
                "Microsoft Windows Desktop Runtime - 8.0.0 (.NET)",
                None,
            ),
        ];

        let mut observer = RecordingRuntimeObserver::default();
        let advisories =
            analyze_installed_runtimes_observed(&apps, &mut observer).expect("analysis");
        assert_eq!(advisories.len(), 1);
        assert!(
            observer
                .progress
                .iter()
                .any(|progress| progress.completed == 2 && progress.total == 2),
            "analysis reports the completed app count"
        );
        assert!(
            observer
                .progress
                .iter()
                .any(|progress| progress.files_scanned >= 1),
            "analysis reports files scanned"
        );
        assert!(
            observer
                .progress
                .iter()
                .any(|progress| { progress.current_app.as_deref() == Some("Contoso App") })
        );

        let mut cancelled = RecordingRuntimeObserver {
            cancel: true,
            ..Default::default()
        };
        assert!(matches!(
            analyze_installed_runtimes_observed(&apps, &mut cancelled),
            Err(PlatformError::ScanCancelled)
        ));
        assert_eq!(
            cancelled.progress.len(),
            1,
            "cancellation is checked before the next app is read"
        );
    }
}
