//! Bounded read-only EXE fingerprinting and offline Authenticode signature inspection.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use unis_core::{AuthenticodeStatus, SilentHint, fingerprint_pe_bytes};

const MAX_HEAD_BYTES: usize = 256 * 1024;
const MAX_TAIL_BYTES: usize = 256 * 1024;

/// Inspect an EXE uninstaller read-only (header + overlay tail) to recognize known installer engines.
/// Never executes or loads the binary.
pub fn fingerprint_installer_file(path: &Path) -> Option<SilentHint> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }

    let head_len = len.min(MAX_HEAD_BYTES);
    let mut buffer = vec![0u8; head_len];
    file.read_exact(&mut buffer).ok()?;

    if len > MAX_HEAD_BYTES {
        let tail_len = (len - MAX_HEAD_BYTES).min(MAX_TAIL_BYTES);
        let tail_start = (len - tail_len) as u64;
        if file.seek(SeekFrom::Start(tail_start)).is_ok() {
            let mut tail = vec![0u8; tail_len];
            if file.read_exact(&mut tail).is_ok() {
                buffer.extend_from_slice(&tail);
            }
        }
    }

    let file_name = path.file_name().and_then(|n| n.to_str());
    fingerprint_pe_bytes(&buffer, file_name)
}

/// Check the Windows Authenticode signature of an executable using cached/local trust only
/// (zero network revocation lookups).
pub fn verify_authenticode_signature(path: &Path) -> AuthenticodeStatus {
    if !path.is_file() {
        return AuthenticodeStatus::Unknown;
    }
    #[cfg(windows)]
    {
        windows_impl::verify_authenticode_signature(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        AuthenticodeStatus::Unknown
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use unis_core::AuthenticodeStatus;
    use windows::Win32::Foundation::{HWND, TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN};
    use windows::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
    };
    use windows::core::PCWSTR;

    pub(super) fn verify_authenticode_signature(path: &Path) -> AuthenticodeStatus {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            hFile: Default::default(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: Valid WINTRUST_DATA and WINTRUST_FILE_INFO pointers outliving the WinVerifyTrust call.
        let status =
            unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        // SAFETY: Releasing the WinVerifyTrust state handle created above.
        let _ = unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) };

        if status == 0 {
            AuthenticodeStatus::SignedValid
        } else if status == TRUST_E_NOSIGNATURE.0 || status == TRUST_E_PROVIDER_UNKNOWN.0 {
            AuthenticodeStatus::Unsigned
        } else {
            AuthenticodeStatus::SignedUntrusted
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unis_core::InstallerEngine;

    #[test]
    fn fingerprints_synthetic_nsis_and_inno_files_without_executing() {
        let temp = tempfile::tempdir().expect("tempdir");
        let nsis_path = temp.path().join("uninstall.exe");
        let mut bytes = vec![0u8; 4096];
        bytes.extend_from_slice(b"NullsoftInst");
        std::fs::write(&nsis_path, bytes).expect("write");

        let hint = fingerprint_installer_file(&nsis_path).expect("nsis detected");
        assert_eq!(hint.engine, InstallerEngine::Nsis);
        assert_eq!(hint.args, vec!["/S"]);
    }
}
