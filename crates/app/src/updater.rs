//! Application-level cryptographically verified update checks and atomic-swap settlement.

use unis_core::{
    Ed25519Verifier, MinisignPublicKey, OFFICIAL_MINISIGN_PUBLIC_KEY, UpdateCheckResult,
    UpdateSettings, build_info, extract_proxy_url, resolve_manifest_urls,
    verify_signed_update_manifest,
};
use unis_platform::{
    RingEd25519Verifier, UpdateTransport, WinHttpUpdateTransport, default_log_dir,
    fetch_manifest_bytes, settle_pending_update,
};

use crate::AppError;

/// Check the configured release channel using native WinHTTP and verify the Minisign
/// signature, anti-downgrade version/channel bindings, and release-notes digest.
pub fn check_for_updates(settings: &UpdateSettings) -> Result<UpdateCheckResult, AppError> {
    let pubkey = MinisignPublicKey::parse(OFFICIAL_MINISIGN_PUBLIC_KEY).map_err(|_| {
        unis_platform::PlatformError::Ipc {
            reason: "invalid pinned Minisign public key",
        }
    })?;
    check_for_updates_with(
        settings,
        build_info::VERSION,
        build_info::ARCH,
        &WinHttpUpdateTransport,
        &pubkey,
        &RingEd25519Verifier,
    )
}

/// Testable update check entry point accepting injected transport, public key, and verifier.
pub fn check_for_updates_with(
    settings: &UpdateSettings,
    current_version: &str,
    arch: &str,
    transport: &dyn UpdateTransport,
    pubkey: &MinisignPublicKey,
    verifier: &dyn Ed25519Verifier,
) -> Result<UpdateCheckResult, AppError> {
    let (manifest_url, sig_url) =
        resolve_manifest_urls(settings).map_err(|_| unis_platform::PlatformError::Ipc {
            reason: "invalid or non-HTTPS update URL",
        })?;
    let proxy = extract_proxy_url(settings);
    let manifest_bytes = fetch_manifest_bytes(transport, &manifest_url, proxy.as_deref())?;
    let sig_bytes = fetch_manifest_bytes(transport, &sig_url, proxy.as_deref())?;
    let sig_text =
        std::str::from_utf8(&sig_bytes).map_err(|_| unis_platform::PlatformError::Ipc {
            reason: "update signature is not valid UTF-8",
        })?;
    verify_signed_update_manifest(
        &manifest_bytes,
        sig_text,
        settings.channel,
        current_version,
        arch,
        pubkey,
        verifier,
        None,
    )
    .map_err(|_| {
        AppError::from(unis_platform::PlatformError::Ipc {
            reason: "update manifest cryptographic verification failed",
        })
    })
}

/// Confirm that a newly swapped build launched cleanly (deleting `.old`), or roll back if unhealthy.
pub fn settle_startup_update_state(launch_healthy: bool) -> bool {
    let Some(state_dir) = default_log_dir() else {
        return false;
    };
    settle_pending_update(&state_dir, launch_healthy).unwrap_or(false)
}
