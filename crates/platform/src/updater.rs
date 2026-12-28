//! Native Windows WinHTTP update transport, real `ring` Ed25519 cryptographic verifier,
//! and atomic executable replacement with automatic launch-check rollback.

use std::fs;
use std::path::{Path, PathBuf};

use ring::signature::{ED25519, UnparsedPublicKey};
use unis_core::{Ed25519Verifier, PendingUpdateState, sha256_hex, validate_https_url};

use crate::{PlatformError, unix_now};

const MAX_UPDATE_MANIFEST_BYTES: usize = 512 * 1024;
const PENDING_UPDATE_FILE: &str = "update-pending.json";

/// Real RFC 8032 Ed25519 cryptographic verifier backed by `ring`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RingEd25519Verifier;

impl Ed25519Verifier for RingEd25519Verifier {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
        UnparsedPublicKey::new(&ED25519, public_key)
            .verify(message, signature)
            .is_ok()
    }
}

/// Transport abstraction for fetching HTTPS update manifests and payloads (mockable in tests).
pub trait UpdateTransport: Send + Sync {
    fn fetch_https(
        &self,
        url: &str,
        proxy_url: Option<&str>,
        max_bytes: usize,
    ) -> Result<Vec<u8>, PlatformError>;
}

/// Production HTTPS transport using native Windows WinHTTP (no OpenSSL dependency).
#[derive(Debug, Clone, Copy, Default)]
pub struct WinHttpUpdateTransport;

impl UpdateTransport for WinHttpUpdateTransport {
    fn fetch_https(
        &self,
        url: &str,
        proxy_url: Option<&str>,
        max_bytes: usize,
    ) -> Result<Vec<u8>, PlatformError> {
        validate_https_url(url).map_err(|_| PlatformError::Ipc {
            reason: "update URL must use HTTPS",
        })?;
        #[cfg(windows)]
        {
            winhttp_get(url, proxy_url, max_bytes)
        }
        #[cfg(not(windows))]
        {
            let _ = (proxy_url, max_bytes);
            Err(PlatformError::Ipc {
                reason: "WinHTTP is only available on Windows",
            })
        }
    }
}

/// Fetch an update manifest (bounded to 512 KiB).
pub fn fetch_manifest_bytes(
    transport: &dyn UpdateTransport,
    url: &str,
    proxy_url: Option<&str>,
) -> Result<Vec<u8>, PlatformError> {
    transport.fetch_https(url, proxy_url, MAX_UPDATE_MANIFEST_BYTES)
}

/// Atomically replace `current_exe` with `new_exe_bytes` after verifying `expected_sha256`,
/// preserving `current_exe.old` and recording [`PendingUpdateState`] in `state_dir` so a failed
/// launch rolls back automatically on the next startup.
pub fn apply_atomic_update_swap(
    current_exe: &Path,
    new_exe_bytes: &[u8],
    expected_sha256: &str,
    previous_version: &str,
    target_version: &str,
    state_dir: &Path,
) -> Result<PendingUpdateState, PlatformError> {
    let actual = sha256_hex(new_exe_bytes);
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(PlatformError::Ipc {
            reason: "downloaded update binary SHA-256 mismatch",
        });
    }
    let parent = current_exe.parent().ok_or(PlatformError::Ipc {
        reason: "invalid executable path for update swap",
    })?;
    let file_name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(PlatformError::Ipc {
            reason: "invalid executable filename",
        })?;
    let staged_new = parent.join(format!("{file_name}.new"));
    let backup_old = parent.join(format!("{file_name}.old"));

    fs::write(&staged_new, new_exe_bytes).map_err(|_| PlatformError::Ipc {
        reason: "write staged update binary",
    })?;

    if backup_old.exists() {
        let _ = fs::remove_file(&backup_old);
    }
    if current_exe.exists() {
        fs::rename(current_exe, &backup_old).map_err(|_| {
            let _ = fs::remove_file(&staged_new);
            PlatformError::Ipc {
                reason: "move current executable to .old backup",
            }
        })?;
    }
    if fs::rename(&staged_new, current_exe).is_err() {
        // Restore previous executable immediately on swap failure.
        let _ = fs::rename(&backup_old, current_exe);
        let _ = fs::remove_file(&staged_new);
        return Err(PlatformError::Ipc {
            reason: "promote staged update executable",
        });
    }

    let pending = PendingUpdateState {
        previous_version: previous_version.to_string(),
        target_version: target_version.to_string(),
        target_exe: current_exe.display().to_string(),
        backup_old_exe: backup_old.display().to_string(),
        started_at: unix_now(),
    };
    let _ = fs::create_dir_all(state_dir);
    let state_bytes = serde_json::to_vec_pretty(&pending).map_err(|_| PlatformError::Ipc {
        reason: "serialize pending update state",
    })?;
    fs::write(state_dir.join(PENDING_UPDATE_FILE), state_bytes).map_err(|_| {
        PlatformError::Ipc {
            reason: "persist pending update state",
        }
    })?;
    Ok(pending)
}

/// Finalize a healthy updated build (cleaning up `.old` & state file), or roll back to `.old`
/// when `launch_healthy` is `false`. Returns `true` if a rollback occurred.
pub fn settle_pending_update(
    state_dir: &Path,
    launch_healthy: bool,
) -> Result<bool, PlatformError> {
    let state_path = state_dir.join(PENDING_UPDATE_FILE);
    if !state_path.exists() {
        return Ok(false);
    }
    let bytes = fs::read(&state_path).map_err(|_| PlatformError::Ipc {
        reason: "read pending update state",
    })?;
    let pending: PendingUpdateState =
        serde_json::from_slice(&bytes).map_err(|_| PlatformError::Ipc {
            reason: "parse pending update state",
        })?;
    let target = PathBuf::from(&pending.target_exe);
    let backup = PathBuf::from(&pending.backup_old_exe);

    if launch_healthy {
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_file(&state_path);
        Ok(false)
    } else {
        if backup.exists() {
            let failed = target.with_extension("failed");
            let _ = fs::remove_file(&failed);
            let _ = fs::rename(&target, &failed);
            fs::rename(&backup, &target).map_err(|_| PlatformError::Ipc {
                reason: "rollback previous executable from .old",
            })?;
            let _ = fs::remove_file(&failed);
        }
        let _ = fs::remove_file(&state_path);
        Ok(true)
    }
}

#[cfg(windows)]
fn winhttp_get(
    url: &str,
    proxy_url: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, PlatformError> {
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
        WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    };
    use windows::core::PCWSTR;

    let (host, port, path) = parse_https_parts(url)?;

    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let agent = to_wide(&format!("unis/{}", unis_core::build_info::VERSION));
    let proxy_wide = proxy_url.map(to_wide);

    let (access_type, proxy_ptr) = match proxy_wide.as_ref() {
        Some(w) => (
            WINHTTP_ACCESS_TYPE_NAMED_PROXY,
            PCWSTR::from_raw(w.as_ptr()),
        ),
        None => (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null()),
    };

    // SAFETY: Calling WinHttpOpen with valid null-terminated wide strings.
    let session = unsafe {
        WinHttpOpen(
            PCWSTR::from_raw(agent.as_ptr()),
            access_type,
            proxy_ptr,
            PCWSTR::null(),
            0,
        )
    };
    if session.is_null() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpOpen failed",
        });
    }

    struct HandleGuard(*mut std::ffi::c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Closing a valid WinHTTP handle owned by this guard.
                let _ = unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    let _session_guard = HandleGuard(session);

    let host_wide = to_wide(&host);
    // SAFETY: Calling WinHttpConnect on a valid session handle with null-terminated host.
    let connect = unsafe { WinHttpConnect(session, PCWSTR::from_raw(host_wide.as_ptr()), port, 0) };
    if connect.is_null() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpConnect failed",
        });
    }
    let _connect_guard = HandleGuard(connect);

    let verb_wide = to_wide("GET");
    let path_wide = to_wide(&path);
    // SAFETY: Opening an HTTPS GET request on the active WinHTTP connection.
    let request = unsafe {
        WinHttpOpenRequest(
            connect,
            PCWSTR::from_raw(verb_wide.as_ptr()),
            PCWSTR::from_raw(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if request.is_null() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpOpenRequest failed",
        });
    }
    let _request_guard = HandleGuard(request);

    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
    let redirect_bytes = redirect_policy.to_ne_bytes();
    // SAFETY: The request handle is valid and the byte slice covers one
    // `DWORD` option value for the duration of the call.
    let redirect = unsafe {
        WinHttpSetOption(
            Some(request),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_bytes),
        )
    };
    if redirect.is_err() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpSetOption redirect policy failed",
        });
    }

    // SAFETY: Sending the prepared HTTPS GET request with no extra headers or body.
    let sent = unsafe { WinHttpSendRequest(request, None, None, 0, 0, 0) };
    if sent.is_err() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpSendRequest failed",
        });
    }

    // SAFETY: Waiting for the HTTPS response headers on the sent request.
    let received = unsafe { WinHttpReceiveResponse(request, std::ptr::null_mut()) };
    if received.is_err() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpReceiveResponse failed",
        });
    }

    let mut status_code: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: Querying numeric HTTP status code into a properly sized `u32` buffer.
    let status_ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status_code).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
    };
    if status_ok.is_err() {
        return Err(PlatformError::Ipc {
            reason: "WinHttpQueryHeaders status query failed",
        });
    }
    if status_code != 200 {
        return Err(PlatformError::UpdateHttp {
            status: status_code.min(u32::from(u16::MAX)) as u16,
        });
    }

    let mut body = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut read = 0u32;
        // SAFETY: Reading response chunks into our stack buffer on the open request handle.
        let ok = unsafe {
            WinHttpReadData(
                request,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            )
        };
        if ok.is_err() {
            return Err(PlatformError::Ipc {
                reason: "WinHttpReadData failed",
            });
        }
        if read == 0 {
            break;
        }
        if body.len().saturating_add(read as usize) > max_bytes {
            return Err(PlatformError::Ipc {
                reason: "update response exceeded size limit",
            });
        }
        body.extend_from_slice(&buf[..read as usize]);
    }
    Ok(body)
}

#[cfg(windows)]
fn parse_https_parts(url: &str) -> Result<(String, u16, String), PlatformError> {
    let rest = url.strip_prefix("https://").ok_or(PlatformError::Ipc {
        reason: "URL must start with https://",
    })?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().map_err(|_| PlatformError::Ipc {
                reason: "invalid port in update URL",
            })?,
        ),
        None => (authority.to_string(), 443),
    };
    if host.is_empty() {
        return Err(PlatformError::Ipc {
            reason: "empty host in update URL",
        });
    }
    Ok((host, port, path.to_string()))
}

#[cfg(test)]
mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use unis_core::{
        MinisignPublicKey, UPDATE_MANIFEST_SCHEMA_VERSION, UpdateAsset, UpdateAssetKind,
        UpdateChannel, UpdateCheckResult, UpdateManifest, encode_base64,
        verify_signed_update_manifest,
    };

    use super::*;

    #[test]
    fn real_ring_ed25519_minisign_round_trip_verifies_and_rejects_tampering() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("pkcs8");
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("keypair");
        let key_id = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];

        let mut pk_bytes = Vec::with_capacity(42);
        pk_bytes.extend_from_slice(b"Ed");
        pk_bytes.extend_from_slice(&key_id);
        pk_bytes.extend_from_slice(keypair.public_key().as_ref());
        let pubkey = MinisignPublicKey::parse(&encode_base64(&pk_bytes)).expect("pubkey");

        let notes = "Signed release notes for 0.2.0";
        let manifest = UpdateManifest {
            schema_version: UPDATE_MANIFEST_SCHEMA_VERSION,
            channel: UpdateChannel::Stable,
            version: "0.2.0".to_string(),
            published_at: "2026-12-27T12:00:00Z".to_string(),
            release_notes: notes.to_string(),
            release_notes_sha256: sha256_hex(notes.as_bytes()),
            assets: vec![UpdateAsset {
                arch: "x64".to_string(),
                kind: UpdateAssetKind::Portable,
                file_name: "unis-0.2.0-x64.exe".to_string(),
                download_url:
                    "https://github.com/MoeexT/unis/releases/download/v0.2.0/unis-0.2.0-x64.exe"
                        .to_string(),
                sha256: sha256_hex(b"new-binary"),
                size_bytes: 10,
            }],
            mldsa_signature: None,
        };
        let raw_manifest = serde_json::to_vec(&manifest).expect("json");
        let data_sig = keypair.sign(&raw_manifest);
        let trusted_comment = "version:0.2.0 channel:stable";
        let mut global_msg = Vec::new();
        global_msg.extend_from_slice(data_sig.as_ref());
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = keypair.sign(&global_msg);

        let mut sig_block = Vec::with_capacity(74);
        sig_block.extend_from_slice(b"Ed");
        sig_block.extend_from_slice(&key_id);
        sig_block.extend_from_slice(data_sig.as_ref());
        let minisig = format!(
            "untrusted comment: unis test manifest\n{}\ntrusted comment: {trusted_comment}\n{}\n",
            encode_base64(&sig_block),
            encode_base64(global_sig.as_ref())
        );

        let verified = verify_signed_update_manifest(
            &raw_manifest,
            &minisig,
            UpdateChannel::Stable,
            "0.1.0",
            "x64",
            &pubkey,
            &RingEd25519Verifier,
            None,
        )
        .expect("real cryptographic verification succeeds");
        assert!(matches!(
            verified,
            UpdateCheckResult::UpdateAvailable { .. }
        ));

        // Flipping a single byte in the manifest must fail cryptographic verification.
        let mut tampered = raw_manifest;
        tampered[0] ^= 0x01;
        assert!(
            verify_signed_update_manifest(
                &tampered,
                &minisig,
                UpdateChannel::Stable,
                "0.1.0",
                "x64",
                &pubkey,
                &RingEd25519Verifier,
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn atomic_update_swap_rolls_back_when_new_build_fails_health_check() {
        let temp = tempfile::tempdir().expect("tempdir");
        let exe = temp.path().join("unis.exe");
        let state_dir = temp.path().join("state");
        fs::write(&exe, b"old-v0.1.0-bytes").expect("write old");

        let new_bytes = b"new-v0.2.0-bytes";
        let pending = apply_atomic_update_swap(
            &exe,
            new_bytes,
            &sha256_hex(new_bytes),
            "0.1.0",
            "0.2.0",
            &state_dir,
        )
        .expect("swap");
        assert_eq!(pending.target_version, "0.2.0");
        assert_eq!(fs::read(&exe).expect("read new"), new_bytes);

        // Simulate failed launch -> automatic rollback restores old executable!
        let rolled_back = settle_pending_update(&state_dir, false).expect("rollback");
        assert!(rolled_back);
        assert_eq!(fs::read(&exe).expect("read restored"), b"old-v0.1.0-bytes");
        assert!(!state_dir.join(PENDING_UPDATE_FILE).exists());
    }
}
