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

const MAX_PE_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FILES_PER_APP: usize = 48;

/// Run a bounded static runtime dependency analysis across `apps`.
/// Unreferenced runtimes are explicitly labeled with [`unis_core::RUNTIME_STATIC_DISCLAIMER`]
/// and NEVER auto-selected.
pub fn analyze_installed_runtimes(apps: &[InstalledApp]) -> Vec<RuntimeAdvisory> {
    let mut installed_runtimes = Vec::new();
    let mut app_references: BTreeMap<RuntimeFamily, Vec<String>> = BTreeMap::new();

    for app in apps {
        if let Some(family) = classify_installed_runtime_name(&app.name) {
            installed_runtimes.push((app.id.clone(), app.name.clone(), family, None));
            continue;
        }
        let Some(install_dir) = app.install_location.as_deref() else {
            continue;
        };
        if !install_dir.is_dir() {
            continue;
        }
        let families = scan_app_folder_for_runtime_refs(install_dir);
        for fam in families {
            app_references
                .entry(fam)
                .or_default()
                .push(app.name.clone());
        }
    }

    build_runtime_advisories(&installed_runtimes, &app_references)
}

/// Inspect up to `MAX_FILES_PER_APP` executables/configs in `dir` read-only for static runtime refs.
pub fn scan_app_folder_for_runtime_refs(dir: &Path) -> BTreeSet<RuntimeFamily> {
    let mut found = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten().take(MAX_FILES_PER_APP) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.ends_with(".runtimeconfig.json") {
            if let Ok(raw) = fs::read_to_string(&path) {
                for fam in parse_runtimeconfig_json(&raw) {
                    found.insert(fam);
                }
            }
        } else if (name.ends_with(".exe") || name.ends_with(".dll"))
            && let Ok(file) = File::open(&path)
        {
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
    found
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
}
