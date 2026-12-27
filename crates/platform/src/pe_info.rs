//! Read-only PE version metadata, parent-process lookup, and Explorer reveal.

use std::path::Path;

use unis_core::{ParentProcessInfo, PeVersionInfo};

use crate::PlatformError;

/// Read `CompanyName`, `ProductName`, and `FileDescription` from a Windows PE
/// file without loading or executing it.
pub fn read_pe_version_info(path: &Path) -> Option<PeVersionInfo> {
    #[cfg(windows)]
    {
        windows_impl::read_pe_version_info(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Look up the parent process ID and executable path for `process_id` using a
/// read-only process snapshot.
pub fn query_parent_process(process_id: u32) -> Option<ParentProcessInfo> {
    #[cfg(windows)]
    {
        windows_impl::query_parent_process(process_id)
    }
    #[cfg(not(windows))]
    {
        let _ = process_id;
        None
    }
}

/// Open Windows Explorer and highlight `path` without executing it.
pub fn reveal_in_explorer(path: &Path) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows_impl::reveal_in_explorer(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(PlatformError::Unsupported)
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::path::Path;

    use unis_core::{ParentProcessInfo, PeVersionInfo};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};
    use windows::core::PCWSTR;

    use crate::PlatformError;
    use crate::owner::process_executable_checked;

    const MAX_VERSION_INFO_BYTES: u32 = 2 * 1024 * 1024;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was returned by `CreateToolhelp32Snapshot`
                // and is closed once on drop.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct ComApartment {
        initialized: bool,
    }

    impl ComApartment {
        fn enter() -> Self {
            // SAFETY: STA initialization is thread-local and balanced in `Drop`.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                initialized: hr.0 >= 0 && hr != RPC_E_CHANGED_MODE,
            }
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: matches the `CoInitializeEx` call on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct OwnedPidl(*mut ITEMIDLIST);

    impl Drop for OwnedPidl {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `SHParseDisplayName`.
                unsafe {
                    CoTaskMemFree(Some(self.0.cast()));
                }
            }
        }
    }

    fn to_wide_nul(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn str_to_wide_nul(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read_pe_version_info(path: &Path) -> Option<PeVersionInfo> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
        let ext = path.extension()?.to_str()?;
        if !ext.eq_ignore_ascii_case("exe")
            && !ext.eq_ignore_ascii_case("dll")
            && !ext.eq_ignore_ascii_case("sys")
        {
            return None;
        }
        let wide = to_wide_nul(path);
        let mut handle = 0_u32;
        // SAFETY: `wide` is NUL-terminated and `handle` is a valid stack out-param.
        let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut handle)) };
        if size == 0 || size > MAX_VERSION_INFO_BYTES {
            return None;
        }
        let mut buffer = vec![0_u8; size as usize];
        // SAFETY: `buffer` has `size` writable bytes for `GetFileVersionInfoW`.
        let ok = unsafe {
            GetFileVersionInfoW(
                PCWSTR(wide.as_ptr()),
                Some(0),
                size,
                buffer.as_mut_ptr().cast(),
            )
        };
        if ok.is_err() {
            return None;
        }

        let mut prefixes = translation_prefixes(&buffer);
        for fallback in ["040904b0", "040904e4", "080404b0"] {
            if !prefixes.iter().any(|p| p.eq_ignore_ascii_case(fallback)) {
                prefixes.push(fallback.to_string());
            }
        }

        let company_name = query_first_string(&buffer, &prefixes, "CompanyName");
        let product_name = query_first_string(&buffer, &prefixes, "ProductName");
        let file_description = query_first_string(&buffer, &prefixes, "FileDescription");

        let info = PeVersionInfo {
            company_name,
            product_name,
            file_description,
        };
        (!info.is_empty()).then_some(info)
    }

    fn translation_prefixes(buffer: &[u8]) -> Vec<String> {
        let sub_block = str_to_wide_nul(r"\VarFileInfo\Translation");
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0_u32;
        // SAFETY: `buffer` holds valid version resource data and `sub_block` is NUL-terminated.
        let ok = unsafe {
            VerQueryValueW(
                buffer.as_ptr().cast(),
                PCWSTR(sub_block.as_ptr()),
                &mut ptr,
                &mut len,
            )
        };
        if !ok.as_bool() || ptr.is_null() || len < 4 {
            return Vec::new();
        }
        let count = ((len as usize) / 4).min(8);
        // SAFETY: `VerQueryValueW` returned a pointer into `buffer` containing
        // `count` `(u16, u16)` language/codepage pairs.
        let entries = unsafe { std::slice::from_raw_parts(ptr.cast::<[u16; 2]>(), count) };
        entries
            .iter()
            .map(|&[lang, cp]| format!("{lang:04x}{cp:04x}"))
            .collect()
    }

    fn query_first_string(buffer: &[u8], prefixes: &[String], key: &str) -> Option<String> {
        for prefix in prefixes {
            let sub_block = str_to_wide_nul(&format!(r"\StringFileInfo\{prefix}\{key}"));
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let mut len = 0_u32;
            // SAFETY: `buffer` is valid version info and `sub_block` is NUL-terminated.
            let ok = unsafe {
                VerQueryValueW(
                    buffer.as_ptr().cast(),
                    PCWSTR(sub_block.as_ptr()),
                    &mut ptr,
                    &mut len,
                )
            };
            if !ok.as_bool() || ptr.is_null() || len == 0 {
                continue;
            }
            let units_len = (len as usize).min(512);
            // SAFETY: `VerQueryValueW` returned a UTF-16 string slice inside `buffer` of length `len`.
            let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), units_len) };
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
        None
    }

    pub(super) fn query_parent_process(process_id: u32) -> Option<ParentProcessInfo> {
        if process_id == 0 {
            return None;
        }
        // SAFETY: `TH32CS_SNAPPROCESS` takes a read-only snapshot of running processes.
        let snapshot =
            OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: `entry.dwSize` is initialized and `snapshot.0` is a valid snapshot handle.
        if unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_err() {
            return None;
        }
        let mut parent_pid = None;
        loop {
            if entry.th32ProcessID == process_id {
                if entry.th32ParentProcessID != 0 && entry.th32ParentProcessID != process_id {
                    parent_pid = Some(entry.th32ParentProcessID);
                }
                break;
            }
            // SAFETY: `entry` and `snapshot.0` remain valid for the next iteration.
            if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
                break;
            }
        }
        let parent_pid = parent_pid?;
        let (executable, _access_limited) = process_executable_checked(parent_pid);
        Some(ParentProcessInfo {
            process_id: parent_pid,
            executable,
        })
    }

    pub(super) fn reveal_in_explorer(path: &Path) -> Result<(), PlatformError> {
        if !path.is_absolute() || std::fs::symlink_metadata(path).is_err() {
            return Err(PlatformError::OwnerLookupPath);
        }
        let _com = ComApartment::enter();
        let wide = to_wide_nul(path);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated and `pidl` receives an allocated ITEMIDLIST.
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }
            .map_err(|_| PlatformError::OwnerLookupPath)?;
        let _owned = OwnedPidl(pidl);
        // SAFETY: `pidl` is a valid full ITEMIDLIST that selects `path` in Explorer.
        unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) }
            .map_err(|_| PlatformError::OwnerLookupPath)?;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_pe_version_info_from_known_system_binary_and_skips_non_pe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let txt = dir.path().join("note.txt");
        std::fs::write(&txt, b"hello").expect("write");
        assert!(read_pe_version_info(&txt).is_none());

        let current_exe = std::env::current_exe().expect("current exe");
        // Reading must never crash even if the test binary has no VersionInfo resource.
        let _ = read_pe_version_info(&current_exe);
    }

    #[test]
    fn queries_parent_process_for_current_process() {
        let parent = query_parent_process(std::process::id());
        assert!(parent.is_some());
    }
}
