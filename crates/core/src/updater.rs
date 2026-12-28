//! Cryptographically verified in-app update protocol: SemVer ordering, signed channel
//! manifests (`latest.json` / `rc.json` / `nightly.json`), Minisign + optional ML-DSA
//! dual-signature verification with anti-downgrade version/channel binding, signed
//! release-notes verification, mirror/proxy URL resolution, and atomic-swap rollback state.

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{UpdateChannel, UpdateSettings, build_info, sha256_hex};

/// Current manifest schema version understood by this client.
pub const UPDATE_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Public GitHub acceleration prefixes offered in Settings. Each prefix takes
/// the complete GitHub URL as its suffix rather than acting as a mirror base.
pub const UPDATE_ACCELERATION_PRESETS: [&str; 3] = [
    "https://gh-proxy.com/",
    "https://gh-proxy.org/",
    "https://ghfast.top/",
];

/// Pinned unis release signing Minisign public key (Ed25519).
/// Replaced with the project's offline release signing key before publishing signed tags.
pub const OFFICIAL_MINISIGN_PUBLIC_KEY: &str =
    "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

/// Semantic version (`major.minor.patch[-prerelease]`) with SemVer 2.0 ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let without_build = trimmed.split('+').next()?;
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) if !pre.is_empty() => (c, Some(pre.to_string())),
            Some(_) => return None,
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.prerelease {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater, // 1.0.0 > 1.0.0-rc.1
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Kind of downloadable release asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateAssetKind {
    Portable,
    Installer,
    Symbols,
}

/// One downloadable binary inside an [`UpdateManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAsset {
    pub arch: String,
    pub kind: UpdateAssetKind,
    pub file_name: String,
    pub download_url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Signed channel update manifest (`latest.json`, `rc.json`, or `nightly.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub channel: UpdateChannel,
    pub version: String,
    pub published_at: String,
    pub release_notes: String,
    pub release_notes_sha256: String,
    pub assets: Vec<UpdateAsset>,
    /// Optional ML-DSA-65 post-quantum dual-signature envelope (base64).
    #[serde(default)]
    pub mldsa_signature: Option<String>,
}

/// Parsed Minisign Ed25519 public key (`RW...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinisignPublicKey {
    pub algorithm: [u8; 2],
    pub key_id: [u8; 8],
    pub public_key: [u8; 32],
}

impl MinisignPublicKey {
    /// Parse either a single-line base64 public key (`RW...`) or a standard 2-line `.pub` file.
    pub fn parse(text: &str) -> Result<Self, UpdateVerifyError> {
        let key_line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("untrusted comment:"))
            .ok_or(UpdateVerifyError::InvalidPublicKey)?;
        let decoded = decode_base64(key_line).ok_or(UpdateVerifyError::InvalidPublicKey)?;
        if decoded.len() != 42 {
            return Err(UpdateVerifyError::InvalidPublicKey);
        }
        let algorithm = [decoded[0], decoded[1]];
        if algorithm != *b"Ed" {
            return Err(UpdateVerifyError::InvalidPublicKey);
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&decoded[2..10]);
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(&decoded[10..42]);
        Ok(Self {
            algorithm,
            key_id,
            public_key,
        })
    }
}

/// Parsed 4-line Minisign signature file (`.minisig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinisignSignature {
    pub untrusted_comment: String,
    pub algorithm: [u8; 2],
    pub key_id: [u8; 8],
    pub signature: [u8; 64],
    pub trusted_comment: String,
    pub global_signature: [u8; 64],
}

impl MinisignSignature {
    pub fn parse(text: &str) -> Result<Self, UpdateVerifyError> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() < 4 {
            return Err(UpdateVerifyError::InvalidSignatureFormat);
        }
        let untrusted_comment = lines[0]
            .strip_prefix("untrusted comment:")
            .ok_or(UpdateVerifyError::InvalidSignatureFormat)?
            .trim()
            .to_string();
        let sig_bytes =
            decode_base64(lines[1].trim()).ok_or(UpdateVerifyError::InvalidSignatureFormat)?;
        if sig_bytes.len() != 74 {
            return Err(UpdateVerifyError::InvalidSignatureFormat);
        }
        let algorithm = [sig_bytes[0], sig_bytes[1]];
        if algorithm != *b"Ed" && algorithm != *b"ED" {
            return Err(UpdateVerifyError::InvalidSignatureFormat);
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&sig_bytes[2..10]);
        let mut signature = [0u8; 64];
        signature.copy_from_slice(&sig_bytes[10..74]);

        let trusted_comment = lines[2]
            .strip_prefix("trusted comment:")
            .ok_or(UpdateVerifyError::InvalidSignatureFormat)?
            .trim()
            .to_string();
        let global_bytes =
            decode_base64(lines[3].trim()).ok_or(UpdateVerifyError::InvalidSignatureFormat)?;
        if global_bytes.len() != 64 {
            return Err(UpdateVerifyError::InvalidSignatureFormat);
        }
        let mut global_signature = [0u8; 64];
        global_signature.copy_from_slice(&global_bytes);

        Ok(Self {
            untrusted_comment,
            algorithm,
            key_id,
            signature,
            trusted_comment,
            global_signature,
        })
    }

    /// True if Minisign pre-hashed (`ED`) mode was used (otherwise pure Ed25519 `Ed`).
    pub fn is_prehashed(&self) -> bool {
        self.algorithm == *b"ED"
    }
}

/// Cryptographic Ed25519 signature verifier injected by `unis-platform`.
pub trait Ed25519Verifier: Send + Sync {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool;
}

/// Optional post-quantum ML-DSA-65 dual-signature verifier hook.
pub trait MldsaVerifier: Send + Sync {
    fn verify_mldsa(&self, message: &[u8], envelope_b64: &str) -> bool;
}

/// Structured errors from manifest verification and anti-downgrade checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateVerifyError {
    InvalidPublicKey,
    InvalidSignatureFormat,
    KeyIdMismatch,
    SignatureRejected,
    GlobalSignatureRejected,
    MldsaSignatureRejected,
    InvalidManifestJson,
    UnsupportedSchemaVersion(u32),
    InvalidSemVer(String),
    VersionBindingMismatch,
    ChannelBindingMismatch,
    DowngradeRejected { current: String, offered: String },
    ReleaseNotesTampered,
    InvalidAssetHash(String),
    InsecureUrl(String),
    InvalidUpdateRoute,
}

impl fmt::Display for UpdateVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPublicKey => write!(f, "invalid Minisign public key"),
            Self::InvalidSignatureFormat => write!(f, "invalid Minisign signature format"),
            Self::KeyIdMismatch => write!(f, "signature key ID does not match pinned release key"),
            Self::SignatureRejected => write!(f, "Ed25519 manifest signature verification failed"),
            Self::GlobalSignatureRejected => {
                write!(f, "Ed25519 trusted-comment global signature failed")
            }
            Self::MldsaSignatureRejected => {
                write!(f, "ML-DSA post-quantum dual signature verification failed")
            }
            Self::InvalidManifestJson => write!(f, "update manifest JSON is malformed"),
            Self::UnsupportedSchemaVersion(v) => {
                write!(f, "unsupported update manifest schema version {v}")
            }
            Self::InvalidSemVer(v) => write!(f, "invalid semantic version '{v}'"),
            Self::VersionBindingMismatch => {
                write!(
                    f,
                    "Minisign trusted comment does not bind the manifest version"
                )
            }
            Self::ChannelBindingMismatch => {
                write!(
                    f,
                    "Minisign trusted comment does not bind the requested update channel"
                )
            }
            Self::DowngradeRejected { current, offered } => {
                write!(
                    f,
                    "anti-downgrade blocked manifest version {offered} (current {current})"
                )
            }
            Self::ReleaseNotesTampered => {
                write!(
                    f,
                    "release notes SHA-256 does not match signed manifest digest"
                )
            }
            Self::InvalidAssetHash(name) => write!(f, "invalid SHA-256 digest for asset '{name}'"),
            Self::InsecureUrl(url) => write!(f, "refused non-HTTPS update URL '{url}'"),
            Self::InvalidUpdateRoute => {
                write!(f, "invalid update mirror, prefix, or proxy route")
            }
        }
    }
}

impl std::error::Error for UpdateVerifyError {}

/// Outcome of verifying a signed update manifest against the running build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum UpdateCheckResult {
    UpToDate {
        current_version: String,
        channel: UpdateChannel,
    },
    UpdateAvailable {
        current_version: String,
        manifest: Box<UpdateManifest>,
        preferred_asset: Option<Box<UpdateAsset>>,
    },
}

/// Persisted state tracking an in-flight atomic executable swap for launch-check rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdateState {
    pub previous_version: String,
    pub target_version: String,
    pub target_exe: String,
    pub backup_old_exe: String,
    pub started_at: u64,
}

/// Channel slug used in manifest filenames and Minisign trusted-comment bindings.
pub fn channel_slug(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Rc => "rc",
        UpdateChannel::Nightly => "nightly",
    }
}

/// Manifest filename for a release channel.
pub fn channel_manifest_filename(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "latest.json",
        UpdateChannel::Rc => "rc.json",
        UpdateChannel::Nightly => "nightly.json",
    }
}

/// Resolve the HTTPS URL for a channel's manifest and its `.minisig` signature,
/// honoring an optional user-configured HTTPS mirror base URL.
pub fn resolve_manifest_urls(
    settings: &UpdateSettings,
) -> Result<(String, String), UpdateVerifyError> {
    let filename = channel_manifest_filename(settings.channel);
    let github_url = format!(
        "https://github.com/{}/releases/latest/download/{filename}",
        build_info::RELEASES_REPO
    );
    let manifest_url = match settings
        .mirror_or_proxy
        .as_deref()
        .map(normalize_update_route)
        .transpose()
        .map_err(|_| UpdateVerifyError::InvalidUpdateRoute)?
        .flatten()
    {
        Some(route) if route.starts_with("proxy:") || route.starts_with("http://") => github_url,
        Some(route) if route.starts_with("prefix:") => {
            format!("{}{github_url}", route.trim_start_matches("prefix:"))
        }
        Some(route) if acceleration_prefix(&route).is_some() => format!("{route}{github_url}"),
        Some(route) => format!("{}/{filename}", route.trim_end_matches('/')),
        None => github_url,
    };
    validate_https_url(&manifest_url)?;
    let sig_url = format!("{manifest_url}.minisig");
    Ok((manifest_url, sig_url))
}

/// Extract the configured HTTP/HTTPS proxy URL.
///
/// The dedicated `proxy` field is authoritative. Older settings stored the
/// proxy in `mirror_or_proxy` with a `proxy:` or `http://` form, so those
/// values remain readable until the settings migration rewrites them.
pub fn extract_proxy_url(settings: &UpdateSettings) -> Option<String> {
    if let Some(proxy) = settings.proxy.as_deref() {
        let normalized = normalize_proxy_setting(proxy).ok().flatten();
        if normalized.is_some() {
            return normalized;
        }
    }
    let raw = settings.mirror_or_proxy.as_deref()?.trim();
    let candidate = raw.strip_prefix("proxy:").unwrap_or(raw);
    if !raw.starts_with("proxy:") && !raw.starts_with("http://") {
        return None;
    }
    normalize_proxy_url(candidate)
}

/// Validate and canonicalize the standalone proxy setting edited in Settings.
pub fn normalize_proxy_setting(raw: &str) -> Result<Option<String>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 512 || raw.chars().any(char::is_whitespace) {
        return Err("proxy is too long or contains whitespace");
    }
    let candidate = raw.strip_prefix("proxy:").unwrap_or(raw);
    normalize_proxy_url(candidate)
        .map(Some)
        .ok_or("proxy must be an HTTP or HTTPS URL with a host")
}

/// Validate the download route edited in Settings, excluding proxy URLs.
///
/// The route and proxy are independent dimensions: a mirror or acceleration
/// prefix changes the download URL, while the proxy changes how that URL is
/// reached. Keeping proxy forms out of this field prevents the UI from
/// presenting them as mutually exclusive choices.
pub fn normalize_mirror_route(raw: &str) -> Result<Option<String>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 512 || raw.chars().any(char::is_whitespace) {
        return Err("update route is too long or contains whitespace");
    }
    if raw.starts_with("proxy:") || raw.starts_with("http://") {
        return Err("proxy belongs in the network proxy setting");
    }
    if let Some(prefix) = raw.strip_prefix("prefix:") {
        return normalize_https_prefix(prefix).map(|value| Some(format!("prefix:{value}")));
    }
    if let Some(preset) = acceleration_prefix(raw) {
        return Ok(Some(preset.to_string()));
    }
    if raw.starts_with("https://") {
        return normalize_https_base(raw).map(Some);
    }
    Err("update route must be an HTTPS mirror or HTTPS prefix")
}

/// Normalize a proxy value from the environment for use as a fallback.
///
/// Environment proxy variables do not carry the `proxy:` disambiguator used by
/// unis settings, so only explicit HTTP/HTTPS proxy URLs are accepted here.
pub fn normalize_environment_proxy(raw: &str) -> Option<String> {
    let candidate = raw.trim().strip_prefix("proxy:").unwrap_or(raw.trim());
    normalize_proxy_url(candidate)
}

/// Validate and canonicalize the editable update route stored in Settings.
///
/// - empty -> direct GitHub
/// - `proxy:https://...`, `proxy:http://...`, or plain `http://...` -> proxy
/// - a known acceleration preset or `prefix:https://...` -> GitHub URL prefix
/// - any other `https://...` -> mirror base URL
pub fn normalize_update_route(raw: &str) -> Result<Option<String>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 512 || raw.chars().any(char::is_whitespace) {
        return Err("update route is too long or contains whitespace");
    }
    if let Some(prefix) = raw.strip_prefix("prefix:") {
        return normalize_https_prefix(prefix).map(|value| Some(format!("prefix:{value}")));
    }
    if let Some(proxy) = raw.strip_prefix("proxy:") {
        return normalize_proxy_url(proxy)
            .map(|value| Some(format!("proxy:{value}")))
            .ok_or("proxy must be an HTTP or HTTPS URL with a host");
    }
    if let Some(preset) = acceleration_prefix(raw) {
        return Ok(Some(preset.to_string()));
    }
    if raw.starts_with("http://") {
        return normalize_proxy_url(raw)
            .map(|value| Some(format!("proxy:{value}")))
            .ok_or("proxy must be an HTTP or HTTPS URL with a host");
    }
    if raw.starts_with("https://") {
        return normalize_https_base(raw).map(Some);
    }
    Err("update route must be an HTTPS mirror, HTTPS prefix, or HTTP/HTTPS proxy")
}

fn acceleration_prefix(raw: &str) -> Option<&'static str> {
    let normalized = raw.trim().trim_end_matches('/');
    UPDATE_ACCELERATION_PRESETS.iter().copied().find(|preset| {
        preset
            .trim_end_matches('/')
            .eq_ignore_ascii_case(normalized)
    })
}

fn normalize_https_base(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or("mirror must use HTTPS")?;
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || trimmed.contains(['?', '#']) {
        return Err("HTTPS mirror must contain a host and no query or fragment");
    }
    Ok(trimmed.to_string())
}

fn normalize_https_prefix(raw: &str) -> Result<String, &'static str> {
    let base = normalize_https_base(raw)?;
    Ok(format!("{base}/"))
}

fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))?;
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || trimmed.contains(['?', '#']) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Extract the published stable tag from GitHub's latest-release API response.
pub fn parse_github_latest_release_tag(raw: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct LatestRelease {
        tag_name: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
    }

    let release: LatestRelease = serde_json::from_slice(raw).ok()?;
    let tag = release.tag_name.trim();
    (!release.draft && !release.prerelease && !tag.is_empty()).then(|| tag.to_string())
}

/// Enforce HTTPS on all update endpoints (blocks plain `http://` MITM downgrade).
pub fn validate_https_url(url: &str) -> Result<(), UpdateVerifyError> {
    if url.starts_with("https://") && url.len() > "https://".len() {
        Ok(())
    } else {
        Err(UpdateVerifyError::InsecureUrl(url.to_string()))
    }
}

/// Verify a channel manifest's Minisign signature, trusted-comment version/channel binding,
/// optional ML-DSA dual signature, signed release notes digest, and anti-downgrade policy.
pub fn verify_signed_update_manifest(
    raw_manifest_bytes: &[u8],
    minisig_text: &str,
    expected_channel: UpdateChannel,
    current_version: &str,
    arch: &str,
    pubkey: &MinisignPublicKey,
    ed25519: &dyn Ed25519Verifier,
    mldsa: Option<&dyn MldsaVerifier>,
) -> Result<UpdateCheckResult, UpdateVerifyError> {
    let sig = MinisignSignature::parse(minisig_text)?;
    if sig.key_id != pubkey.key_id {
        return Err(UpdateVerifyError::KeyIdMismatch);
    }

    // Standard Ed25519 Minisign signs the raw manifest bytes (for `Ed`) or pre-hash.
    if sig.is_prehashed() {
        // Pure Ed25519 (`Ed`) is enforced for manifest signing so no BLAKE2b mismatch occurs.
        return Err(UpdateVerifyError::InvalidSignatureFormat);
    }
    if !ed25519.verify(&pubkey.public_key, raw_manifest_bytes, &sig.signature) {
        return Err(UpdateVerifyError::SignatureRejected);
    }

    // Global signature authenticates `signature || trusted_comment` (prevents tampering with
    // trusted comment version/channel bindings).
    let mut global_msg = Vec::with_capacity(64 + sig.trusted_comment.len());
    global_msg.extend_from_slice(&sig.signature);
    global_msg.extend_from_slice(sig.trusted_comment.as_bytes());
    if !ed25519.verify(&pubkey.public_key, &global_msg, &sig.global_signature) {
        return Err(UpdateVerifyError::GlobalSignatureRejected);
    }

    let manifest: UpdateManifest = serde_json::from_slice(raw_manifest_bytes)
        .map_err(|_| UpdateVerifyError::InvalidManifestJson)?;
    if manifest.schema_version != UPDATE_MANIFEST_SCHEMA_VERSION {
        return Err(UpdateVerifyError::UnsupportedSchemaVersion(
            manifest.schema_version,
        ));
    }

    // Optional post-quantum ML-DSA dual-signature verification.
    if let (Some(verifier), Some(mldsa_sig)) = (mldsa, manifest.mldsa_signature.as_deref())
        && !verifier.verify_mldsa(raw_manifest_bytes, mldsa_sig)
    {
        return Err(UpdateVerifyError::MldsaSignatureRejected);
    }

    // Verify anti-downgrade version and channel binding inside the signed trusted comment.
    let expected_version_token = format!("version:{}", manifest.version);
    if !sig
        .trusted_comment
        .split_whitespace()
        .any(|tok| tok == expected_version_token)
    {
        return Err(UpdateVerifyError::VersionBindingMismatch);
    }
    let expected_channel_token = format!("channel:{}", channel_slug(expected_channel));
    if manifest.channel != expected_channel
        || !sig
            .trusted_comment
            .split_whitespace()
            .any(|tok| tok == expected_channel_token)
    {
        return Err(UpdateVerifyError::ChannelBindingMismatch);
    }

    // Verify signed release notes digest.
    let actual_notes_hash = sha256_hex(manifest.release_notes.as_bytes());
    if !actual_notes_hash.eq_ignore_ascii_case(&manifest.release_notes_sha256) {
        return Err(UpdateVerifyError::ReleaseNotesTampered);
    }

    // Validate every advertised asset URL and SHA-256 format.
    for asset in &manifest.assets {
        validate_https_url(&asset.download_url)?;
        if !crate::is_valid_sha256_hex(&asset.sha256) {
            return Err(UpdateVerifyError::InvalidAssetHash(asset.file_name.clone()));
        }
    }

    // Anti-downgrade SemVer comparison.
    let current = SemVer::parse(current_version)
        .ok_or_else(|| UpdateVerifyError::InvalidSemVer(current_version.to_string()))?;
    let offered = SemVer::parse(&manifest.version)
        .ok_or_else(|| UpdateVerifyError::InvalidSemVer(manifest.version.clone()))?;

    match offered.cmp(&current) {
        Ordering::Less => Err(UpdateVerifyError::DowngradeRejected {
            current: current.to_string(),
            offered: offered.to_string(),
        }),
        Ordering::Equal => Ok(UpdateCheckResult::UpToDate {
            current_version: current.to_string(),
            channel: expected_channel,
        }),
        Ordering::Greater => {
            let preferred_asset = manifest
                .assets
                .iter()
                .find(|a| a.arch.eq_ignore_ascii_case(arch) && a.kind == UpdateAssetKind::Portable)
                .or_else(|| {
                    manifest
                        .assets
                        .iter()
                        .find(|a| a.arch.eq_ignore_ascii_case(arch))
                })
                .cloned();
            Ok(UpdateCheckResult::UpdateAvailable {
                current_version: current.to_string(),
                manifest: Box::new(manifest),
                preferred_asset: preferred_asset.map(Box::new),
            })
        }
    }
}

/// Pure-Rust standard Base64 decoder (no external crate dependency in `unis-core`).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = b64_val(chunk[0])?;
        let b = b64_val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = b64_val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = b64_val(chunk[3])?;
                out.push((c << 6) | d);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

/// Pure-Rust standard Base64 encoder (used for building test fixtures and signed envelopes).
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AcceptAllVerifier;
    impl Ed25519Verifier for AcceptAllVerifier {
        fn verify(&self, _: &[u8; 32], _: &[u8], _: &[u8; 64]) -> bool {
            true
        }
    }

    struct RejectAllVerifier;
    impl Ed25519Verifier for RejectAllVerifier {
        fn verify(&self, _: &[u8; 32], _: &[u8], _: &[u8; 64]) -> bool {
            false
        }
    }

    fn fake_key_and_sig(version: &str, channel: &str) -> (MinisignPublicKey, String) {
        let mut pk_raw = Vec::with_capacity(42);
        pk_raw.extend_from_slice(b"Ed");
        pk_raw.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        pk_raw.extend_from_slice(&[9u8; 32]);
        let pubkey = MinisignPublicKey::parse(&encode_base64(&pk_raw)).expect("valid pubkey");

        let mut sig_raw = Vec::with_capacity(74);
        sig_raw.extend_from_slice(b"Ed");
        sig_raw.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        sig_raw.extend_from_slice(&[7u8; 64]);
        let global_raw = [8u8; 64];

        let minisig = format!(
            "untrusted comment: unis release manifest\n{}\ntrusted comment: version:{version} channel:{channel}\n{}\n",
            encode_base64(&sig_raw),
            encode_base64(&global_raw)
        );
        (pubkey, minisig)
    }

    fn sample_manifest(version: &str, channel: UpdateChannel) -> Vec<u8> {
        let notes = "Fixed bugs and improved startup.";
        let manifest = UpdateManifest {
            schema_version: UPDATE_MANIFEST_SCHEMA_VERSION,
            channel,
            version: version.to_string(),
            published_at: "2026-12-27T00:00:00Z".to_string(),
            release_notes: notes.to_string(),
            release_notes_sha256: sha256_hex(notes.as_bytes()),
            assets: vec![UpdateAsset {
                arch: "x64".to_string(),
                kind: UpdateAssetKind::Portable,
                file_name: format!("unis-{version}-x64.exe"),
                download_url: format!(
                    "https://github.com/MoeexT/unis/releases/download/v{version}/unis-{version}-x64.exe"
                ),
                sha256: sha256_hex(b"portable-exe-bytes"),
                size_bytes: 18,
            }],
            mldsa_signature: None,
        };
        serde_json::to_vec(&manifest).expect("manifest json")
    }

    #[test]
    fn semver_ordering_handles_prerelease_and_numeric_identifiers() {
        let a = SemVer::parse("1.0.0-rc.1").unwrap();
        let b = SemVer::parse("1.0.0-rc.2").unwrap();
        let c = SemVer::parse("1.0.0-rc.10").unwrap();
        let d = SemVer::parse("1.0.0").unwrap();
        let e = SemVer::parse("v1.0.1").unwrap();
        assert!(a < b);
        assert!(b < c);
        assert!(c < d);
        assert!(d < e);
    }

    #[test]
    fn verifies_upgrade_and_blocks_downgrade_tampering_and_bad_signature() {
        let (pubkey, sig) = fake_key_and_sig("0.2.0", "stable");
        let manifest = sample_manifest("0.2.0", UpdateChannel::Stable);

        let res = verify_signed_update_manifest(
            &manifest,
            &sig,
            UpdateChannel::Stable,
            "0.1.0",
            "x64",
            &pubkey,
            &AcceptAllVerifier,
            None,
        )
        .expect("valid upgrade");
        assert!(matches!(res, UpdateCheckResult::UpdateAvailable { .. }));

        // Anti-downgrade blocks 0.2.0 when already on 0.3.0.
        let downgrade = verify_signed_update_manifest(
            &manifest,
            &sig,
            UpdateChannel::Stable,
            "0.3.0",
            "x64",
            &pubkey,
            &AcceptAllVerifier,
            None,
        );
        assert!(matches!(
            downgrade,
            Err(UpdateVerifyError::DowngradeRejected { .. })
        ));

        // Signature rejection blocks untrusted bytes.
        let bad_sig = verify_signed_update_manifest(
            &manifest,
            &sig,
            UpdateChannel::Stable,
            "0.1.0",
            "x64",
            &pubkey,
            &RejectAllVerifier,
            None,
        );
        assert_eq!(bad_sig, Err(UpdateVerifyError::SignatureRejected));

        // Mismatched version binding in trusted comment is rejected.
        let (_, wrong_binding) = fake_key_and_sig("0.9.9", "stable");
        let mismatch = verify_signed_update_manifest(
            &manifest,
            &wrong_binding,
            UpdateChannel::Stable,
            "0.1.0",
            "x64",
            &pubkey,
            &AcceptAllVerifier,
            None,
        );
        assert_eq!(mismatch, Err(UpdateVerifyError::VersionBindingMismatch));
    }

    #[test]
    fn resolves_channel_urls_with_https_mirror_and_proxy_extraction() {
        let mut settings = UpdateSettings::default();
        let (m, s) = resolve_manifest_urls(&settings).expect("default urls");
        assert!(m.ends_with("/latest.json"));
        assert!(s.ends_with("/latest.json.minisig"));

        settings.channel = UpdateChannel::Rc;
        settings.mirror_or_proxy = Some("https://mirror.example.org/unis/".to_string());
        let (m2, _) = resolve_manifest_urls(&settings).expect("mirror urls");
        assert_eq!(m2, "https://mirror.example.org/unis/rc.json");

        settings.mirror_or_proxy = Some("proxy:http://127.0.0.1:7890".to_string());
        assert_eq!(
            extract_proxy_url(&settings).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        let (proxied, _) = resolve_manifest_urls(&settings).expect("proxied urls");
        assert!(proxied.starts_with("https://github.com/"));

        settings.mirror_or_proxy = Some("https://gh-proxy.com/".to_string());
        let (prefixed, _) = resolve_manifest_urls(&settings).expect("prefixed urls");
        assert!(
            prefixed.starts_with("https://gh-proxy.com/https://github.com/"),
            "an acceleration preset prefixes the complete GitHub URL: {prefixed}"
        );
        assert!(extract_proxy_url(&settings).is_none());
    }

    #[test]
    fn proxy_and_acceleration_route_compose_independently() {
        let mut settings = UpdateSettings {
            mirror_or_proxy: Some("https://ghfast.top/".to_string()),
            proxy: Some("http://127.0.0.1:7890".to_string()),
            ..UpdateSettings::default()
        };
        let (manifest, _) = resolve_manifest_urls(&settings).expect("accelerated urls");
        assert!(manifest.starts_with("https://ghfast.top/https://github.com/"));
        assert_eq!(
            extract_proxy_url(&settings).as_deref(),
            Some("http://127.0.0.1:7890")
        );

        settings.proxy = Some("proxy:https://proxy.example:8443/".to_string());
        assert_eq!(
            extract_proxy_url(&settings).as_deref(),
            Some("https://proxy.example:8443")
        );

        let migrated = UpdateSettings {
            mirror_or_proxy: Some("proxy:http://127.0.0.1:7890".to_string()),
            ..UpdateSettings::default()
        }
        .normalized();
        assert_eq!(migrated.mirror_or_proxy, None);
        assert_eq!(migrated.proxy.as_deref(), Some("http://127.0.0.1:7890"));

        assert_eq!(normalize_proxy_setting("  "), Ok(None));
        assert_eq!(
            normalize_proxy_setting("http://127.0.0.1:7890/").unwrap(),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert!(normalize_proxy_setting("ftp://example.test").is_err());
        assert_eq!(
            normalize_mirror_route("https://gh-proxy.org").unwrap(),
            Some("https://gh-proxy.org/".to_string())
        );
        assert!(normalize_mirror_route("http://127.0.0.1:7890").is_err());
    }

    #[test]
    fn editable_update_routes_are_validated_and_canonicalized() {
        assert_eq!(normalize_update_route("   "), Ok(None));
        assert_eq!(
            normalize_update_route("https://gh-proxy.org").unwrap(),
            Some("https://gh-proxy.org/".to_string())
        );
        assert_eq!(
            normalize_update_route("prefix:https://accelerator.example").unwrap(),
            Some("prefix:https://accelerator.example/".to_string())
        );
        assert_eq!(
            normalize_update_route("http://127.0.0.1:7890/").unwrap(),
            Some("proxy:http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            normalize_update_route("proxy:https://proxy.example:8443").unwrap(),
            Some("proxy:https://proxy.example:8443".to_string())
        );
        assert_eq!(
            normalize_update_route("https://mirror.example/unis/").unwrap(),
            Some("https://mirror.example/unis".to_string())
        );
        assert!(normalize_update_route("http://").is_err());
        assert!(normalize_update_route("ftp://example.test").is_err());
        assert_eq!(
            normalize_environment_proxy(" http://127.0.0.1:7890/ "),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(normalize_environment_proxy("not a proxy"), None);
    }
}
