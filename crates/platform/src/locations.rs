//! Resolve standard Windows locations without trusting only environment variables.

use unis_core::SystemLocations;

/// Return current-user and machine locations reported by Windows.
pub fn current_system_locations() -> SystemLocations {
    system::current_system_locations()
}

#[cfg(windows)]
mod system {
    use std::path::PathBuf;

    use unis_core::SystemLocations;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_CommonStartMenu, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads,
        FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesX86, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData,
        FOLDERID_StartMenu, FOLDERID_Windows, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    };
    use windows::core::GUID;

    pub fn current_system_locations() -> SystemLocations {
        SystemLocations {
            windows_dir: known_folder(&FOLDERID_Windows),
            program_files: known_folder(&FOLDERID_ProgramFiles),
            program_files_x86: known_folder(&FOLDERID_ProgramFilesX86),
            program_data: known_folder(&FOLDERID_ProgramData),
            local_app_data: known_folder(&FOLDERID_LocalAppData),
            roaming_app_data: known_folder(&FOLDERID_RoamingAppData),
            user_profile: known_folder(&FOLDERID_Profile),
            documents: known_folder(&FOLDERID_Documents),
            desktop: known_folder(&FOLDERID_Desktop),
            downloads: known_folder(&FOLDERID_Downloads),
            public_desktop: known_folder(&FOLDERID_PublicDesktop),
            start_menu: known_folder(&FOLDERID_StartMenu),
            common_start_menu: known_folder(&FOLDERID_CommonStartMenu),
        }
    }

    fn known_folder(id: &GUID) -> Option<PathBuf> {
        // SAFETY: `id` is a static known-folder identifier and a null token
        // requests the current user's profile.
        let raw = unsafe { SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) }.ok()?;
        // SAFETY: the API returns a NUL-terminated UTF-16 string allocated by COM.
        let path = unsafe { raw.to_string() }.ok();
        // SAFETY: `raw` was allocated by SHGetKnownFolderPath and is freed once here.
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        path.filter(|value| !value.is_empty()).map(PathBuf::from)
    }
}

#[cfg(not(windows))]
mod system {
    use unis_core::SystemLocations;

    pub fn current_system_locations() -> SystemLocations {
        SystemLocations::default()
    }
}
