//! Read installed-application entries from the Windows registry.
//!
//! Enumeration is read-only. Entries come from both HKLM and HKCU and from
//! both registry views; on 64-bit Windows the 32-bit view maps to
//! `WOW6432Node`.

use unis_core::{RegistryHive, RegistryView};

use crate::PlatformError;

/// Subkey path under `HKLM` / `HKCU` that holds uninstall entries.
pub const UNINSTALL_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// Raw values read from one `…\CurrentVersion\Uninstall\<key>` subkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallEntry {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub key: String,
    pub display_name: String,
    pub display_version: Option<String>,
    pub publisher: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub estimated_size_kb: Option<u32>,
    pub install_date: Option<String>,
    pub release_type: Option<String>,
    pub parent_key_name: Option<String>,
    pub system_component: bool,
    pub windows_installer: bool,
}

/// Optional rich registry metadata read lazily for details, Modify/Repair, and links.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RegistryExtraMetadata {
    pub modify_path: Option<String>,
    pub url_info_about: Option<String>,
    pub help_link: Option<String>,
    pub no_modify: bool,
    pub no_remove: bool,
}

/// Read `ModifyPath`, `URLInfoAbout`, `HelpLink`, `NoModify`, and `NoRemove` for one Uninstall entry.
pub fn read_uninstall_extra_metadata(
    hive: RegistryHive,
    view: RegistryView,
    key: &str,
) -> RegistryExtraMetadata {
    #[cfg(windows)]
    {
        system::read_extra_metadata(hive, view, key).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let _ = (hive, view, key);
        RegistryExtraMetadata::default()
    }
}

/// Source of uninstall entries.
///
/// Tests inject an in-memory implementation instead of touching the real
/// registry; production code uses [`WindowsRegistry`].
pub trait UninstallRegistry {
    /// Read every uninstall entry visible to the current user.
    fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError>;
}

/// The real Windows registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsRegistry;

#[cfg(windows)]
mod system {
    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW,
        RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{
        RegistryExtraMetadata, UNINSTALL_KEY_PATH, UninstallEntry, UninstallRegistry,
        WindowsRegistry,
    };
    use crate::PlatformError;
    use unis_core::{RegistryHive, RegistryView};

    /// Registry values are bounded so malformed data cannot force a huge allocation.
    const MAX_VALUE_BYTES: u32 = 1024 * 1024;
    const KEY_NAME_CHARS: usize = 256;

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful RegOpenKeyExW call and
            // is not used again after this drop.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn registry_error(key: &str, code: WIN32_ERROR) -> PlatformError {
        PlatformError::Registry {
            key: key.to_string(),
            code: code.0,
        }
    }

    fn open_key(
        root: HKEY,
        subkey: &str,
        view: RegistryView,
    ) -> Result<Option<OwnedKey>, PlatformError> {
        let access = match view {
            RegistryView::Registry64 => KEY_READ | KEY_WOW64_64KEY,
            RegistryView::Registry32 => KEY_READ | KEY_WOW64_32KEY,
        };
        let name = wide(subkey);
        let mut handle = HKEY::default();
        // SAFETY: `name` is NUL-terminated and `handle` is a valid out pointer.
        let code =
            unsafe { RegOpenKeyExW(root, PCWSTR(name.as_ptr()), None, access, &raw mut handle) };
        if code == ERROR_SUCCESS {
            Ok(Some(OwnedKey(handle)))
        } else if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            Ok(None)
        } else {
            Err(registry_error(subkey, code))
        }
    }

    fn subkey_names(parent: &OwnedKey) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_CHARS];
        let mut index = 0u32;
        loop {
            let mut length = KEY_NAME_CHARS as u32;
            // SAFETY: `buffer` is valid for `length` UTF-16 code units and
            // every optional pointer is null.
            let code = unsafe {
                RegEnumKeyExW(
                    parent.0,
                    index,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if code == ERROR_SUCCESS {
                names.push(String::from_utf16_lossy(&buffer[..length as usize]));
                index += 1;
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(registry_error(UNINSTALL_KEY_PATH, code));
            }
        }
        Ok(names)
    }

    fn query_raw(key: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let name = wide(name);
        let mut value_type = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        // SAFETY: `name` is NUL-terminated; a null data pointer asks for the
        // required size and both out pointers are valid.
        let code = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut value_type),
                None,
                Some(&raw mut size),
            )
        };
        if code != ERROR_SUCCESS || size == 0 || size > MAX_VALUE_BYTES {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        // SAFETY: `data` has `size` bytes and is only borrowed during the call.
        let code = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut value_type),
                Some(data.as_mut_ptr()),
                Some(&raw mut size),
            )
        };
        if code != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        Some((value_type, data))
    }

    fn read_string(key: HKEY, name: &str) -> Option<String> {
        let (value_type, data) = query_raw(key, name)?;
        if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }

    fn read_dword(key: HKEY, name: &str) -> Option<u32> {
        let (value_type, data) = query_raw(key, name)?;
        if value_type != REG_DWORD || data.len() != 4 {
            return None;
        }
        Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
    }

    fn read_entry(
        hive: RegistryHive,
        view: RegistryView,
        parent: HKEY,
        key: &str,
    ) -> Option<UninstallEntry> {
        let subkey = open_key(parent, key, view).ok().flatten()?;
        let display_name = read_string(subkey.0, "DisplayName")?;
        if display_name.trim().is_empty() {
            return None;
        }
        Some(UninstallEntry {
            hive,
            view,
            key: key.to_string(),
            display_name,
            display_version: read_string(subkey.0, "DisplayVersion"),
            publisher: read_string(subkey.0, "Publisher"),
            install_location: read_string(subkey.0, "InstallLocation"),
            display_icon: read_string(subkey.0, "DisplayIcon"),
            uninstall_string: read_string(subkey.0, "UninstallString"),
            quiet_uninstall_string: read_string(subkey.0, "QuietUninstallString"),
            estimated_size_kb: read_dword(subkey.0, "EstimatedSize"),
            install_date: read_string(subkey.0, "InstallDate"),
            release_type: read_string(subkey.0, "ReleaseType"),
            parent_key_name: read_string(subkey.0, "ParentKeyName"),
            system_component: read_dword(subkey.0, "SystemComponent")
                .is_some_and(|value| value != 0),
            windows_installer: read_dword(subkey.0, "WindowsInstaller")
                .is_some_and(|value| value != 0),
        })
    }

    pub(super) fn read_extra_metadata(
        hive: RegistryHive,
        view: RegistryView,
        key: &str,
    ) -> Option<RegistryExtraMetadata> {
        let root = match hive {
            RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
            RegistryHive::CurrentUser => HKEY_CURRENT_USER,
        };
        let parent = open_key(root, UNINSTALL_KEY_PATH, view).ok()??;
        let subkey = open_key(parent.0, key, view).ok()??;
        Some(RegistryExtraMetadata {
            modify_path: read_string(subkey.0, "ModifyPath"),
            url_info_about: read_string(subkey.0, "URLInfoAbout"),
            help_link: read_string(subkey.0, "HelpLink"),
            no_modify: read_dword(subkey.0, "NoModify").is_some_and(|v| v != 0),
            no_remove: read_dword(subkey.0, "NoRemove").is_some_and(|v| v != 0),
        })
    }

    impl UninstallRegistry for WindowsRegistry {
        fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError> {
            let mut entries = Vec::new();
            // HKCU's Uninstall key is shared between the 64-bit and 32-bit
            // views, so reading it twice would duplicate every per-user entry.
            let targets = [
                (
                    RegistryHive::LocalMachine,
                    HKEY_LOCAL_MACHINE,
                    RegistryView::Registry64,
                ),
                (
                    RegistryHive::LocalMachine,
                    HKEY_LOCAL_MACHINE,
                    RegistryView::Registry32,
                ),
                (
                    RegistryHive::CurrentUser,
                    HKEY_CURRENT_USER,
                    RegistryView::Registry64,
                ),
            ];
            for (hive, root, view) in targets {
                let Some(parent) = open_key(root, UNINSTALL_KEY_PATH, view)? else {
                    continue;
                };
                for name in subkey_names(&parent)? {
                    if let Some(entry) = read_entry(hive, view, parent.0, &name) {
                        entries.push(entry);
                    }
                }
            }
            Ok(entries)
        }
    }
}

#[cfg(not(windows))]
impl UninstallRegistry for WindowsRegistry {
    fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}
