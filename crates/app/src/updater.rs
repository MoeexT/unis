//! Application-level cryptographically verified update checks and atomic-swap settlement.

use unis_core::{
    Ed25519Verifier, MinisignPublicKey, OFFICIAL_MINISIGN_PUBLIC_KEY, SemVer, UpdateChannel,
    UpdateCheckResult, UpdateSettings, build_info, extract_proxy_url, normalize_environment_proxy,
    normalize_update_route, parse_github_latest_release_tag, resolve_manifest_urls,
    verify_signed_update_manifest,
};
use unis_platform::{
    PlatformError, RingEd25519Verifier, UpdateTransport, WinHttpUpdateTransport, default_log_dir,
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
    let fallback_proxy = if extract_proxy_url(settings).is_none() {
        environment_proxy()
    } else {
        None
    };
    check_for_updates_with_fallback(
        settings,
        build_info::VERSION,
        build_info::ARCH,
        &WinHttpUpdateTransport,
        &pubkey,
        &RingEd25519Verifier,
        fallback_proxy.as_deref(),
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
    check_for_updates_with_fallback(
        settings,
        current_version,
        arch,
        transport,
        pubkey,
        verifier,
        None,
    )
}

fn check_for_updates_with_fallback(
    settings: &UpdateSettings,
    current_version: &str,
    arch: &str,
    transport: &dyn UpdateTransport,
    pubkey: &MinisignPublicKey,
    verifier: &dyn Ed25519Verifier,
    fallback_proxy: Option<&str>,
) -> Result<UpdateCheckResult, AppError> {
    let (manifest_url, sig_url) =
        resolve_manifest_urls(settings).map_err(|_| unis_platform::PlatformError::Ipc {
            reason: "invalid or non-HTTPS update URL",
        })?;
    let proxy = extract_proxy_url(settings).or_else(|| fallback_proxy.map(str::to_string));
    let manifest_bytes = match fetch_manifest_bytes(transport, &manifest_url, proxy.as_deref()) {
        Ok(bytes) => bytes,
        Err(manifest_error) => {
            if should_fallback_to_release_metadata(settings, &manifest_error) {
                return check_release_without_signed_manifest(
                    settings.channel,
                    current_version,
                    transport,
                    proxy.as_deref(),
                );
            }
            return Err(manifest_error.into());
        }
    };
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

fn environment_proxy() -> Option<String> {
    ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"]
        .into_iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .and_then(|value| normalize_environment_proxy(&value))
        })
}

fn should_fallback_to_release_metadata(settings: &UpdateSettings, error: &PlatformError) -> bool {
    if settings.channel != UpdateChannel::Stable
        || !matches!(error, PlatformError::UpdateHttp { status: 404 })
    {
        return false;
    }
    match settings
        .mirror_or_proxy
        .as_deref()
        .map(normalize_update_route)
    {
        None => true,
        Some(Ok(None)) => true,
        Some(Ok(Some(route))) => route.starts_with("proxy:"),
        Some(Err(_)) => false,
    }
}

fn check_release_without_signed_manifest(
    channel: UpdateChannel,
    current_version: &str,
    transport: &dyn UpdateTransport,
    proxy: Option<&str>,
) -> Result<UpdateCheckResult, AppError> {
    let api_url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        build_info::RELEASES_REPO
    );
    let body = fetch_manifest_bytes(transport, &api_url, proxy)?;
    let tag = parse_github_latest_release_tag(&body).ok_or(PlatformError::Ipc {
        reason: "latest GitHub release metadata is invalid",
    })?;
    let current = SemVer::parse(current_version).ok_or(PlatformError::Ipc {
        reason: "current build version is not valid SemVer",
    })?;
    let latest = SemVer::parse(&tag).ok_or(PlatformError::Ipc {
        reason: "latest GitHub release tag is not valid SemVer",
    })?;
    if latest <= current {
        return Ok(UpdateCheckResult::UpToDate {
            current_version: current_version.to_string(),
            channel,
        });
    }
    Err(PlatformError::Ipc {
        reason: "latest release does not include a signed update manifest",
    }
    .into())
}

/// Confirm that a newly swapped build launched cleanly (deleting `.old`), or roll back if unhealthy.
pub fn settle_startup_update_state(launch_healthy: bool) -> bool {
    let Some(state_dir) = default_log_dir() else {
        return false;
    };
    settle_pending_update(&state_dir, launch_healthy).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MissingManifestTransport {
        release_tag: &'static str,
    }

    impl UpdateTransport for MissingManifestTransport {
        fn fetch_https(
            &self,
            url: &str,
            _proxy_url: Option<&str>,
            _max_bytes: usize,
        ) -> Result<Vec<u8>, PlatformError> {
            if url.ends_with(".json") {
                return Err(PlatformError::UpdateHttp { status: 404 });
            }
            if url.ends_with("/releases/latest") {
                return Ok(format!(
                    r#"{{"tag_name":"{}","draft":false,"prerelease":false}}"#,
                    self.release_tag
                )
                .into_bytes());
            }
            Err(PlatformError::UpdateHttp { status: 500 })
        }
    }

    struct RejectAllVerifier;

    impl Ed25519Verifier for RejectAllVerifier {
        fn verify(&self, _public_key: &[u8; 32], _message: &[u8], _signature: &[u8; 64]) -> bool {
            false
        }
    }

    fn pinned_key() -> MinisignPublicKey {
        MinisignPublicKey::parse(OFFICIAL_MINISIGN_PUBLIC_KEY).expect("pinned key")
    }

    #[test]
    fn missing_legacy_manifest_falls_back_to_release_tag_without_trusting_unsigned_data() {
        let result = check_for_updates_with(
            &UpdateSettings::default(),
            "0.1.0",
            "x64",
            &MissingManifestTransport {
                release_tag: "v0.1.0",
            },
            &pinned_key(),
            &RejectAllVerifier,
        )
        .expect("current legacy release is recognized as up to date");
        assert_eq!(
            result,
            UpdateCheckResult::UpToDate {
                current_version: "0.1.0".to_string(),
                channel: UpdateChannel::Stable,
            }
        );
    }

    #[test]
    fn newer_release_without_signed_manifest_never_becomes_an_installable_update() {
        let error = check_for_updates_with(
            &UpdateSettings::default(),
            "0.1.0",
            "x64",
            &MissingManifestTransport {
                release_tag: "v0.2.0",
            },
            &pinned_key(),
            &RejectAllVerifier,
        )
        .expect_err("unsigned release metadata must not produce an update");
        assert!(error.to_string().contains("signed update manifest"));
    }
}
