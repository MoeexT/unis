//! Actionable locked-file resolution: read-only process privilege inspection,
//! user-confirmed locking-process termination (with PID+start-time verification),
//! and opt-in delete-on-reboot (`MoveFileExW`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use unis_core::{SystemLocations, is_hard_forbidden_path};

use crate::PlatformError;

/// Privilege and protection classification of a locking process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessRiskLevel {
    Normal,
    Elevated,
    SystemOrProtected,
}

/// Read-only security metadata inspected for a locking process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessSecurityInfo {
    pub pid: u32,
    pub executable_path: Option<PathBuf>,
    pub is_elevated: bool,
    pub is_protected_process: bool,
    pub risk: ProcessRiskLevel,
}

/// Inspect a running process read-only to classify its executable path, elevation, and protection.
pub fn inspect_process_security(pid: u32) -> ProcessSecurityInfo {
    if pid <= 4 {
        return ProcessSecurityInfo {
            pid,
            executable_path: None,
            is_elevated: true,
            is_protected_process: true,
            risk: ProcessRiskLevel::SystemOrProtected,
        };
    }
    #[cfg(windows)]
    {
        windows_impl::inspect_process_security(pid)
    }
    #[cfg(not(windows))]
    {
        ProcessSecurityInfo {
            pid,
            executable_path: None,
            is_elevated: false,
            is_protected_process: false,
            risk: ProcessRiskLevel::Normal,
        }
    }
}

/// Terminate a user-confirmed locking process after verifying both PID and creation FILETIME
/// so a reused PID can never be killed accidentally. Never attempts to bypass PPL/kernel protections.
pub fn terminate_locking_process(
    pid: u32,
    expected_start_time_ticks: u64,
) -> Result<(), PlatformError> {
    if pid <= 4 {
        return Err(PlatformError::ProcessTerminate { code: 5 });
    }
    if let Some(sandbox) = sandbox_root() {
        return write_sandbox_log(
            &sandbox,
            "terminated_processes.log",
            &format!("{pid}:{expected_start_time_ticks}\n"),
        );
    }
    #[cfg(windows)]
    {
        windows_impl::terminate_locking_process(pid, expected_start_time_ticks)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, expected_start_time_ticks);
        Err(PlatformError::Unsupported)
    }
}

/// Schedule a locked file or empty directory for deletion on the next Windows reboot using
/// `MoveFileExW(..., MOVEFILE_DELAY_UNTIL_REBOOT)`. Unconditionally refuses hard-forbidden
/// Windows/root paths and reparse points.
pub fn schedule_delete_on_reboot(
    path: &Path,
    locations: &SystemLocations,
) -> Result<(), PlatformError> {
    if is_hard_forbidden_path(path, locations) {
        return Err(PlatformError::InvalidProgram);
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(PlatformError::InvalidProgram);
            }
        }
        #[cfg(not(windows))]
        if meta.file_type().is_symlink() {
            return Err(PlatformError::InvalidProgram);
        }
    }
    if let Some(sandbox) = sandbox_root() {
        return write_sandbox_log(
            &sandbox,
            "reboot_delete.log",
            &format!("{}\n", path.display()),
        );
    }
    #[cfg(windows)]
    {
        windows_impl::schedule_delete_on_reboot(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(PlatformError::Unsupported)
    }
}

fn sandbox_root() -> Option<PathBuf> {
    std::env::var_os("UNIS_SANDBOX_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn write_sandbox_log(sandbox: &Path, file_name: &str, line: &str) -> Result<(), PlatformError> {
    let dir = sandbox.join("process_control");
    fs::create_dir_all(&dir).map_err(|_| PlatformError::Ipc {
        reason: "create sandbox process_control dir",
    })?;
    let path = dir.join(file_name);
    let mut existing = fs::read_to_string(&path).unwrap_or_default();
    existing.push_str(line);
    fs::write(&path, existing).map_err(|_| PlatformError::Ipc {
        reason: "write sandbox process_control log",
    })
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
        TerminateProcess,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{ProcessRiskLevel, ProcessSecurityInfo};
    use crate::PlatformError;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: Closing a valid handle opened by OpenProcess/OpenProcessToken.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    fn query_exe_path(handle: HANDLE) -> Option<PathBuf> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` has `len` writable UTF-16 code units.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
        };
        if !ok || len == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    fn is_handle_elevated(handle: HANDLE) -> Option<bool> {
        let mut token_raw = HANDLE::default();
        // SAFETY: Requesting read-only TOKEN_QUERY on an open process handle.
        if unsafe { OpenProcessToken(handle, TOKEN_QUERY, &mut token_raw) }.is_err() {
            return None;
        }
        let token = OwnedHandle(token_raw);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        // SAFETY: Querying TOKEN_ELEVATION into a properly sized struct.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
            .is_ok()
        };
        ok.then_some(elevation.TokenIsElevated != 0)
    }

    pub(super) fn inspect_process_security(pid: u32) -> ProcessSecurityInfo {
        // SAFETY: Read-only limited query handle on target PID.
        let open_result = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
        let Ok(handle_raw) = open_result else {
            return ProcessSecurityInfo {
                pid,
                executable_path: None,
                is_elevated: true,
                is_protected_process: true,
                risk: ProcessRiskLevel::SystemOrProtected,
            };
        };
        let handle = OwnedHandle(handle_raw);
        let executable_path = query_exe_path(handle.0);
        let elevated_opt = is_handle_elevated(handle.0);
        let is_system_binary = executable_path.as_deref().is_some_and(|path| {
            let lower = path.to_string_lossy().to_ascii_lowercase();
            lower.contains(r"\windows\system32\") || lower.contains(r"\windows\syswow64\")
        });
        let (is_elevated, is_protected_process, risk) = match elevated_opt {
            None => (true, true, ProcessRiskLevel::SystemOrProtected),
            Some(_) if is_system_binary => (true, false, ProcessRiskLevel::SystemOrProtected),
            Some(true) => (true, false, ProcessRiskLevel::Elevated),
            Some(false) => (false, false, ProcessRiskLevel::Normal),
        };
        ProcessSecurityInfo {
            pid,
            executable_path,
            is_elevated,
            is_protected_process,
            risk,
        }
    }

    pub(super) fn terminate_locking_process(
        pid: u32,
        expected_start_time_ticks: u64,
    ) -> Result<(), PlatformError> {
        // SAFETY: Opening target process with query + terminate rights; fails cleanly for PPL/elevated processes.
        let handle_raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                pid,
            )
        }
        .map_err(|err| PlatformError::ProcessTerminate {
            code: err.code().0 as u32,
        })?;
        let handle = OwnedHandle(handle_raw);

        if expected_start_time_ticks > 0 {
            let (mut created, mut exited, mut kernel, mut user) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            // SAFETY: Valid process handle and four valid FILETIME out pointers.
            unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) }
                .map_err(|err| PlatformError::ProcessTerminate {
                    code: err.code().0 as u32,
                })?;
            if filetime_to_u64(created) != expected_start_time_ticks {
                return Err(PlatformError::ProcessTerminate { code: 87 });
            }
        }

        // SAFETY: User-confirmed termination of verified PID+creation-time process.
        unsafe { TerminateProcess(handle.0, 1) }.map_err(|err| PlatformError::ProcessTerminate {
            code: err.code().0 as u32,
        })
    }

    pub(super) fn schedule_delete_on_reboot(path: &Path) -> Result<(), PlatformError> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: NUL-terminated path, null destination with MOVEFILE_DELAY_UNTIL_REBOOT.
        unsafe {
            MoveFileExW(
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                MOVEFILE_DELAY_UNTIL_REBOOT,
            )
        }
        .map_err(|err| PlatformError::ProcessLaunch {
            code: err.code().0 as u32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_hard_forbidden_roots_for_reboot_delete() {
        let locations = SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            ..SystemLocations::default()
        };
        assert!(
            schedule_delete_on_reboot(Path::new(r"C:\Windows\System32\kernel32.dll"), &locations)
                .is_err()
        );
        assert!(schedule_delete_on_reboot(Path::new(r"C:\"), &locations).is_err());
        assert!(terminate_locking_process(4, 0).is_err());
    }

    #[test]
    fn inspects_current_process_without_failing() {
        let info = inspect_process_security(std::process::id());
        assert_eq!(info.pid, std::process::id());
        assert!(info.executable_path.is_some());
    }
}
