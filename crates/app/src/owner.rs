//! Read-only ownership lookup use cases.

use std::path::PathBuf;

use unis_core::{InstalledApp, OwnerObservation, OwnerWindow, OwnershipLookup, lookup_ownership};
use unis_platform::{list_owner_windows as platform_windows, observe_path};

use crate::{AppError, list_installed};

/// List visible top-level windows for the ownership picker.
pub fn list_owner_windows() -> Result<Vec<OwnerWindow>, AppError> {
    Ok(platform_windows()?)
}

/// Look up which installed apps own a file or folder.
pub fn lookup_owner_path(input: &str) -> Result<OwnershipLookup, AppError> {
    let observed = observe_path(input)?;
    let installed = list_installed()?;
    Ok(lookup_owner_path_with(
        &installed,
        observed.path,
        observed.directory,
    ))
}

/// Look up a known, absolute path against an installed-app snapshot.
pub fn lookup_owner_path_with(
    installed: &[InstalledApp],
    path: PathBuf,
    directory: bool,
) -> OwnershipLookup {
    lookup_ownership(installed, &OwnerObservation::path(path, directory))
}

/// Look up which installed apps own a window's process and title.
pub fn lookup_owner_window(window: &OwnerWindow) -> Result<OwnershipLookup, AppError> {
    let installed = list_installed()?;
    Ok(lookup_owner_window_with(&installed, window))
}

/// Look up a known window against an installed-app snapshot.
pub fn lookup_owner_window_with(
    installed: &[InstalledApp],
    window: &OwnerWindow,
) -> OwnershipLookup {
    lookup_ownership(installed, &OwnerObservation::from_window(window))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unis_core::{AppSource, InstallScope, OwnershipEvidence, RegistryHive, RegistryView};

    fn installed(id: &str, name: &str, location: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: None,
            install_location: Some(PathBuf::from(location)),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    #[test]
    fn looks_up_paths_against_an_installed_snapshot() {
        let apps = vec![installed(
            "registry:hklm:64:Contoso",
            "Contoso Editor",
            r"C:\Program Files\Contoso",
        )];
        let lookup = lookup_owner_path_with(
            &apps,
            PathBuf::from(r"C:\Program Files\Contoso\bin\editor.exe"),
            false,
        );
        let best = lookup.best().expect("match");
        assert_eq!(best.app_id, "registry:hklm:64:Contoso");
        assert_eq!(best.evidence, OwnershipEvidence::RegisteredInstallLocation);
    }

    #[test]
    fn looks_up_windows_against_an_installed_snapshot() {
        let apps = vec![
            installed(
                "registry:hklm:64:Contoso",
                "Contoso Editor",
                r"C:\Program Files\Contoso",
            ),
            installed(
                "registry:hklm:64:Fabrikam",
                "Fabrikam Viewer",
                r"C:\Program Files\Fabrikam",
            ),
        ];
        let window = OwnerWindow {
            title: "Contoso Editor - Untitled".to_string(),
            process_id: 4242,
            executable: Some(PathBuf::from(r"C:\Program Files\Contoso\editor.exe")),
        };
        let lookup = lookup_owner_window_with(&apps, &window);
        assert_eq!(
            lookup.best().expect("match").app_id,
            "registry:hklm:64:Contoso"
        );
        assert_eq!(lookup.matches.len(), 1);
        assert_eq!(lookup.orphan_name.as_deref(), Some("editor"));
    }
}
