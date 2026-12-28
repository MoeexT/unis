//! Optional per-user Windows integrations: HKCU PATH, Explorer context menu, and Regedit jump.
//!
//! All registry writes are strictly per-user (`HKEY_CURRENT_USER`) and reversible.
//! When `UNIS_SANDBOX_ROOT` is set, operations stay inside a sandbox marker file and never
//! touch the live Windows Registry or spawn `regedit.exe`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::PlatformError;

/// Normalize a directory path string for case-insensitive Windows PATH comparison.
fn normalize_path_segment(segment: &str) -> String {
    let trimmed = segment.trim().trim_matches('"');
    let without_trailing = trimmed.trim_end_matches(['\\', '/']);
    without_trailing.to_ascii_lowercase()
}

/// Check whether `dir` is already present in a semicolon-separated Windows `PATH` value.
pub fn path_contains_dir(path_value: &str, dir: &Path) -> bool {
    let target = normalize_path_segment(&dir.to_string_lossy());
    if target.is_empty() {
        return false;
    }
    path_value
        .split(';')
        .any(|segment| normalize_path_segment(segment) == target)
}

/// Append `dir` to a semicolon-separated Windows `PATH` string if not already present.
/// Returns `(updated_value, changed)`.
pub fn add_dir_to_path_value(path_value: &str, dir: &Path) -> (String, bool) {
    if path_contains_dir(path_value, dir) {
        return (path_value.to_string(), false);
    }
    let dir_str = dir.to_string_lossy();
    let trimmed = path_value.trim_end_matches(';');
    let updated = if trimmed.is_empty() {
        dir_str.into_owned()
    } else {
        format!("{trimmed};{dir_str}")
    };
    (updated, true)
}

/// Remove every case-insensitive match of `dir` from a semicolon-separated Windows `PATH` string.
/// Returns `(updated_value, changed)`.
pub fn remove_dir_from_path_value(path_value: &str, dir: &Path) -> (String, bool) {
    let target = normalize_path_segment(&dir.to_string_lossy());
    if target.is_empty() {
        return (path_value.to_string(), false);
    }
    let mut kept = Vec::new();
    let mut changed = false;
    for segment in path_value.split(';') {
        if normalize_path_segment(segment) == target {
            changed = true;
            continue;
        }
        if !segment.is_empty() {
            kept.push(segment);
        }
    }
    (kept.join(";"), changed)
}

/// Toggle whether `bin_dir` is registered in the current user's `HKCU\Environment\Path`.
pub fn set_user_cli_path(enabled: bool, bin_dir: &Path) -> Result<bool, PlatformError> {
    if let Some(sandbox) = sandbox_root() {
        return write_sandbox_flag(&sandbox, "cli_on_path", enabled, &bin_dir.to_string_lossy())
            .map(|()| true);
    }
    #[cfg(windows)]
    {
        windows_impl::set_user_cli_path(enabled, bin_dir)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, bin_dir);
        Err(PlatformError::Unsupported)
    }
}

/// Toggle the optional per-user Explorer context menu ("Locate with unis") under `HKCU\Software\Classes`.
pub fn set_explorer_context_menu(enabled: bool, exe_path: &Path) -> Result<(), PlatformError> {
    if let Some(sandbox) = sandbox_root() {
        return write_sandbox_flag(
            &sandbox,
            "explorer_context_menu",
            enabled,
            &exe_path.to_string_lossy(),
        );
    }
    #[cfg(windows)]
    {
        windows_impl::set_explorer_context_menu(enabled, exe_path)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, exe_path);
        Err(PlatformError::Unsupported)
    }
}

/// Best-effort cleanup of per-user HKCU integrations during self-uninstall.
pub fn clean_user_integrations() {
    if sandbox_root().is_some() {
        return;
    }
    #[cfg(windows)]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let _ = windows_impl::set_user_cli_path(false, dir);
            }
            let _ = windows_impl::set_explorer_context_menu(false, &exe);
        }
    }
}

/// Open Windows Registry Editor navigated directly to `reg_path` (e.g. `HKEY_LOCAL_MACHINE\SOFTWARE\...`).
pub fn open_registry_key_in_regedit(reg_path: &str) -> Result<(), PlatformError> {
    let trimmed = reg_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(PlatformError::InvalidProgram);
    }
    if let Some(sandbox) = sandbox_root() {
        return write_sandbox_flag(&sandbox, "last_regedit_key", true, trimmed);
    }
    #[cfg(windows)]
    {
        windows_impl::open_registry_key_in_regedit(trimmed)
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Unsupported)
    }
}

fn sandbox_root() -> Option<PathBuf> {
    std::env::var_os("UNIS_SANDBOX_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn write_sandbox_flag(
    sandbox: &Path,
    name: &str,
    enabled: bool,
    payload: &str,
) -> Result<(), PlatformError> {
    let dir = sandbox.join("integration");
    fs::create_dir_all(&dir).map_err(|_| PlatformError::Ipc {
        reason: "create sandbox integration dir",
    })?;
    let file = dir.join(format!("{name}.txt"));
    if enabled {
        fs::write(&file, payload).map_err(|_| PlatformError::Ipc {
            reason: "write sandbox integration marker",
        })
    } else {
        let _ = fs::remove_file(&file);
        Ok(())
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;

    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, LPARAM, WPARAM,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_EXPAND_SZ,
        REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
        RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::{PCWSTR, w};

    use super::{add_dir_to_path_value, remove_dir_from_path_value};
    use crate::PlatformError;

    const EXPLORER_VERB_KEYS: [&str; 3] = [
        r"Software\Classes\*\shell\unis_locate",
        r"Software\Classes\Directory\shell\unis_locate",
        r"Software\Classes\lnkfile\shell\unis_locate",
    ];

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was opened or created by a Windows registry API and is closed once.
                let _ = unsafe { RegCloseKey(self.0) };
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_reg_string(key: HKEY, value_name: &str) -> Result<Option<String>, PlatformError> {
        let name = wide(value_name);
        let mut kind = REG_VALUE_TYPE::default();
        let mut bytes: u32 = 0;
        // SAFETY: Querying size of a value from a valid open `HKEY`.
        let status = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                key: value_name.to_string(),
                code: status.0,
            });
        }
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        let mut actual_bytes = (buffer.len() * 2) as u32;
        // SAFETY: `buffer` has `actual_bytes` bytes of writable memory for the registry value.
        let status = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                Some(buffer.as_mut_ptr().cast::<u8>()),
                Some(&mut actual_bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                key: value_name.to_string(),
                code: status.0,
            });
        }
        let chars = (actual_bytes as usize) / 2;
        let slice = &buffer[..chars.min(buffer.len())];
        let trimmed = slice
            .iter()
            .rposition(|&c| c != 0)
            .map_or(&[][..], |end| &slice[..=end]);
        Ok(Some(
            std::ffi::OsString::from_wide(trimmed)
                .to_string_lossy()
                .into_owned(),
        ))
    }

    fn u16_as_bytes(slice: &[u16]) -> &[u8] {
        // SAFETY: Every `u16` has a valid byte representation of length `slice.len() * 2`.
        unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), slice.len() * 2) }
    }

    fn write_reg_string(
        key: HKEY,
        value_name: Option<&str>,
        value: &str,
        expand: bool,
    ) -> Result<(), PlatformError> {
        let name = value_name.map(wide);
        let data = wide(value);
        let bytes = u16_as_bytes(&data);
        let kind = if expand { REG_EXPAND_SZ } else { REG_SZ };
        // SAFETY: `key` is a valid HKEY opened with `KEY_SET_VALUE`, and `bytes` points to valid NUL-terminated UTF-16 data.
        let status = unsafe {
            RegSetValueExW(
                key,
                name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
                Some(0),
                kind,
                Some(bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                key: value_name.unwrap_or("(Default)").to_string(),
                code: status.0,
            });
        }
        Ok(())
    }

    fn broadcast_environment_change() {
        let env = wide("Environment");
        // SAFETY: Broadcasting `WM_SETTINGCHANGE` with NUL-terminated `"Environment"` and a short timeout.
        let _ = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(env.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1500,
                None,
            )
        };
    }

    pub(super) fn set_user_cli_path(enabled: bool, bin_dir: &Path) -> Result<bool, PlatformError> {
        let subkey = wide("Environment");
        let mut handle = HKEY::default();
        // SAFETY: Opening `HKCU\Environment` with read/write access for the current user.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ | KEY_SET_VALUE,
                &mut handle,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                key: r"HKCU\Environment".to_string(),
                code: status.0,
            });
        }
        let key = OwnedKey(handle);
        let current = read_reg_string(key.0, "Path")?.unwrap_or_default();
        let (updated, changed) = if enabled {
            add_dir_to_path_value(&current, bin_dir)
        } else {
            remove_dir_from_path_value(&current, bin_dir)
        };
        if !changed {
            return Ok(false);
        }
        write_reg_string(key.0, Some("Path"), &updated, true)?;
        broadcast_environment_change();
        Ok(true)
    }

    pub(super) fn set_explorer_context_menu(
        enabled: bool,
        exe_path: &Path,
    ) -> Result<(), PlatformError> {
        let exe_str = exe_path.to_string_lossy();
        let command = format!("\"{exe_str}\" locate \"%1\"");
        let icon = format!("\"{exe_str}\",0");

        for verb_key in EXPLORER_VERB_KEYS {
            if !enabled {
                let wide_key = wide(verb_key);
                // SAFETY: Removing only our own HKCU verb subkey tree if it exists.
                let status =
                    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide_key.as_ptr())) };
                if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
                    return Err(PlatformError::Registry {
                        key: verb_key.to_string(),
                        code: status.0,
                    });
                }
                continue;
            }

            let wide_key = wide(verb_key);
            let mut verb_handle = HKEY::default();
            // SAFETY: Creating per-user Explorer shell verb key under `HKCU\Software\Classes`.
            let status = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(wide_key.as_ptr()),
                    Some(0),
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    None,
                    &mut verb_handle,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                return Err(PlatformError::Registry {
                    key: verb_key.to_string(),
                    code: status.0,
                });
            }
            let verb = OwnedKey(verb_handle);
            write_reg_string(verb.0, None, "Locate with unis", false)?;
            write_reg_string(verb.0, Some("Icon"), &icon, false)?;

            let cmd_sub = wide("command");
            let mut cmd_handle = HKEY::default();
            // SAFETY: Creating `command` subkey beneath our newly created verb key.
            let status = unsafe {
                RegCreateKeyExW(
                    verb.0,
                    PCWSTR(cmd_sub.as_ptr()),
                    Some(0),
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    None,
                    &mut cmd_handle,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                return Err(PlatformError::Registry {
                    key: format!(r"{verb_key}\command"),
                    code: status.0,
                });
            }
            let cmd = OwnedKey(cmd_handle);
            write_reg_string(cmd.0, None, &command, false)?;
        }
        Ok(())
    }

    pub(super) fn open_registry_key_in_regedit(reg_path: &str) -> Result<(), PlatformError> {
        let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit");
        let mut handle = HKEY::default();
        // SAFETY: Creating/opening current user's Regedit LastKey preference.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut handle,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                key: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Applets\Regedit".to_string(),
                code: status.0,
            });
        }
        let key = OwnedKey(handle);
        write_reg_string(key.0, Some("LastKey"), reg_path, false)?;
        // SAFETY: All strings are static NUL-terminated literals and ShellExecuteW
        // owns no borrowed state after returning. Using the shell lets Windows
        // request elevation for regedit instead of failing CreateProcess with 740.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("regedit.exe"),
                w!("-m"),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result.0 as isize) <= 32 {
            // SAFETY: GetLastError reads the thread-local status from the
            // immediately preceding ShellExecuteW call.
            let code = unsafe { GetLastError() }.0;
            return Err(PlatformError::ProcessLaunch {
                code: if code == 0 { 1 } else { code },
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_add_and_remove_are_case_insensitive_and_idempotent() {
        let dir = Path::new(r"C:\Users\Contoso\AppData\Local\Programs\unis\");
        let initial = r"C:\Windows\System32;C:\Tools";
        assert!(!path_contains_dir(initial, dir));

        let (added, changed) = add_dir_to_path_value(initial, dir);
        assert!(changed);
        assert!(path_contains_dir(
            &added,
            Path::new(r"c:\users\contoso\appdata\local\programs\unis")
        ));

        let (added_again, changed_again) = add_dir_to_path_value(&added, dir);
        assert!(!changed_again);
        assert_eq!(added_again, added);

        let (removed, removed_changed) = remove_dir_from_path_value(
            &added,
            Path::new(r"c:\users\contoso\appdata\local\programs\unis"),
        );
        assert!(removed_changed);
        assert_eq!(removed, r"C:\Windows\System32;C:\Tools");
    }

    #[test]
    fn empty_path_handles_add_and_remove_cleanly() {
        let dir = Path::new(r"C:\Tools\unis");
        let (added, changed) = add_dir_to_path_value("", dir);
        assert!(changed);
        assert_eq!(added, r"C:\Tools\unis");
        let (removed, removed_changed) = remove_dir_from_path_value(&added, dir);
        assert!(removed_changed);
        assert_eq!(removed, "");
    }
}
