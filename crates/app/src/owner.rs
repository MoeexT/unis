//! Read-only ownership lookup, interactive window picker, and Explorer reveal
//! use cases.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use unis_core::{InstalledApp, OwnerObservation, OwnerWindow, OwnershipLookup, lookup_ownership};
use unis_platform::{
    PathObservation, WindowPickOutcome, WindowPickerCopy, list_owner_windows as platform_windows,
    observe_path, pick_window_interactive, query_parent_process, read_pe_version_info,
    reveal_in_explorer as platform_reveal,
};

use crate::{AppError, list_installed};

/// List visible top-level windows for the ownership picker.
pub fn list_owner_windows() -> Result<Vec<OwnerWindow>, AppError> {
    Ok(platform_windows()?)
}

/// Observe a typed or dropped path (resolving `.lnk` shortcuts and PE metadata)
/// without matching against installed applications yet.
pub fn observe_owner_path(input: &str) -> Result<OwnerObservation, AppError> {
    Ok(observation_from_path(observe_path(input)?))
}

fn observation_from_path(observed: PathObservation) -> OwnerObservation {
    match observed {
        PathObservation::FileOrDir {
            path,
            directory,
            pe_info,
        } => OwnerObservation::path_with_pe(path, directory, pe_info),
        PathObservation::Shortcut { shortcut, pe_info } => {
            OwnerObservation::shortcut(shortcut, pe_info)
        }
    }
}

/// Look up which installed apps own a file, folder, or `.lnk` shortcut.
pub fn lookup_owner_path(input: &str) -> Result<OwnershipLookup, AppError> {
    let observation = observe_owner_path(input)?;
    let installed = list_installed()?;
    Ok(lookup_ownership(&installed, &observation))
}

/// Look up a known, absolute path against an installed-app snapshot.
pub fn lookup_owner_path_with(
    installed: &[InstalledApp],
    path: PathBuf,
    directory: bool,
) -> OwnershipLookup {
    lookup_ownership(installed, &OwnerObservation::path(path, directory))
}

/// Look up which installed apps own a window's process and title, enriching
/// PE version info and parent-process clues when not already populated.
pub fn lookup_owner_window(window: &OwnerWindow) -> Result<OwnershipLookup, AppError> {
    let mut enriched = window.clone();
    if enriched.pe_info.is_none()
        && let Some(exe) = enriched.executable.as_deref()
    {
        enriched.pe_info = read_pe_version_info(exe);
    }
    if enriched.parent_process.is_none() && enriched.process_id != 0 {
        enriched.parent_process = query_parent_process(enriched.process_id);
    }
    let installed = list_installed()?;
    Ok(lookup_owner_window_with(&installed, &enriched))
}

/// Look up a known window against an installed-app snapshot.
pub fn lookup_owner_window_with(
    installed: &[InstalledApp],
    window: &OwnerWindow,
) -> OwnershipLookup {
    lookup_ownership(installed, &OwnerObservation::from_window(window))
}

/// Launch the read-only interactive screen window picker and look up the picked
/// window against the installed-application inventory. Returns `Ok(None)` when
/// the user cancels picking.
pub fn pick_owner_window(
    cancel: &AtomicBool,
    copy: WindowPickerCopy,
) -> Result<Option<OwnershipLookup>, AppError> {
    match pick_window_interactive(cancel, copy)? {
        WindowPickOutcome::Cancelled => Ok(None),
        WindowPickOutcome::Picked(window) => {
            let installed = list_installed()?;
            Ok(Some(lookup_owner_window_with(&installed, &window)))
        }
    }
}

/// Highlight an existing file or folder in Windows Explorer without running it.
pub fn reveal_in_explorer(path: &Path) -> Result<(), AppError> {
    Ok(platform_reveal(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unis_core::{
        AppSource, InstallScope, OwnershipEvidence, RegistryHive, RegistryView, ShortcutInfo,
    };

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
    fn looks_up_windows_and_shortcuts_against_an_installed_snapshot() {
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
        let window = OwnerWindow::new(
            "Contoso Editor - Untitled",
            4242,
            Some(PathBuf::from(r"C:\Program Files\Contoso\editor.exe")),
        );
        let lookup = lookup_owner_window_with(&apps, &window);
        assert_eq!(
            lookup.best().expect("match").app_id,
            "registry:hklm:64:Contoso"
        );
        assert_eq!(lookup.matches.len(), 1);
        assert_eq!(lookup.orphan_name.as_deref(), Some("editor"));

        let shortcut_obs = OwnerObservation::shortcut(
            ShortcutInfo {
                shortcut_path: PathBuf::from(r"C:\Users\Contoso\Desktop\Editor.lnk"),
                target_path: Some(PathBuf::from(r"C:\Program Files\Contoso\editor.exe")),
                arguments: None,
                working_dir: None,
                target_exists: true,
            },
            None,
        );
        let shortcut_lookup = lookup_ownership(&apps, &shortcut_obs);
        assert_eq!(
            shortcut_lookup.best().expect("shortcut match").app_id,
            "registry:hklm:64:Contoso"
        );
    }
}
