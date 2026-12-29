//! Quarantine manifest, verification helpers and registry export text.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::hash::{Sha256, hex_encode};
use crate::leftover::{LeftoverTarget, SystemLocations, backup_target_protection_reason};
use crate::model::{RegistryHive, RegistryView};
use crate::snapshot::RegistryKeyRef;
use crate::windows_path::NormalizedPath;

pub const BACKUP_MANIFEST_VERSION: u32 = 1;
pub const BACKUP_MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupFileKind {
    File,
    Directory,
}

/// One filesystem entry used to compute a directory tree digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeItem {
    pub relative_path: String,
    pub kind: BackupFileKind,
    pub size_bytes: u64,
    pub sha256: Option<[u8; 32]>,
}

/// Deterministic digest over a directory tree's relative entries.
///
/// Entries are sorted by case-folded relative path, then exact path. Files
/// contribute their size and content hash; directories keep empty folders in
/// the digest.
pub fn directory_tree_digest(items: &[TreeItem]) -> String {
    let mut sorted: Vec<&TreeItem> = items.iter().collect();
    sorted.sort_by(|left, right| {
        (left.relative_path.to_lowercase(), &left.relative_path)
            .cmp(&(right.relative_path.to_lowercase(), &right.relative_path))
    });

    let mut hasher = Sha256::new();
    for item in sorted {
        hasher.update(&[match item.kind {
            BackupFileKind::File => b'F',
            BackupFileKind::Directory => b'D',
        }]);
        let path = item.relative_path.as_bytes();
        hasher.update(&(path.len() as u64).to_le_bytes());
        hasher.update(path);
        if let Some(hash) = &item.sha256 {
            hasher.update(&item.size_bytes.to_le_bytes());
            hasher.update(hash);
        }
    }
    hex_encode(&hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryValueRecord {
    pub name: String,
    pub value_type: u32,
    pub data: Vec<u8>,
}

/// Full content of a registry key and its descendants captured before deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryKeyBackup {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub path: String,
    #[serde(default)]
    pub values: Vec<RegistryValueRecord>,
    #[serde(default)]
    pub subkeys: Vec<RegistryKeyBackup>,
}

impl RegistryKeyBackup {
    /// Total values across this key and every descendant.
    pub fn value_count(&self) -> u64 {
        let own = self.values.len() as u64;
        own + self.subkeys.iter().map(Self::value_count).sum::<u64>()
    }

    /// Total descendant keys, excluding this key.
    pub fn subkey_count(&self) -> u64 {
        self.subkeys
            .iter()
            .map(|subkey| 1 + subkey.subkey_count())
            .sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryValueBackup {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub path: String,
    pub value: RegistryValueRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackupPayload {
    File {
        stored_path: String,
        size_bytes: u64,
        sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_unix: Option<u64>,
    },
    Directory {
        stored_path: String,
        size_bytes: u64,
        sha256: String,
        file_count: u64,
        directory_count: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_unix: Option<u64>,
    },
    RegistryKey {
        export_path: String,
        metadata_path: String,
        export_sha256: String,
        metadata_sha256: String,
        size_bytes: u64,
        value_count: u64,
        subkey_count: u64,
    },
    RegistryValue {
        export_path: String,
        metadata_path: String,
        export_sha256: String,
        metadata_sha256: String,
        size_bytes: u64,
    },
}

impl BackupPayload {
    pub fn size_bytes(&self) -> u64 {
        match self {
            Self::File { size_bytes, .. }
            | Self::Directory { size_bytes, .. }
            | Self::RegistryKey { size_bytes, .. }
            | Self::RegistryValue { size_bytes, .. } => *size_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupEntry {
    pub target: LeftoverTarget,
    pub captured_at: u64,
    pub payload: BackupPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub version: u32,
    pub id: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    pub entries: Vec<BackupEntry>,
}

impl BackupManifest {
    pub fn new(id: impl Into<String>, created_at: u64) -> Self {
        Self {
            version: BACKUP_MANIFEST_VERSION,
            id: id.into(),
            created_at,
            app_id: None,
            app_name: None,
            entries: Vec::new(),
        }
    }

    pub fn summary(&self) -> BackupSummary {
        BackupSummary {
            id: self.id.clone(),
            created_at: self.created_at,
            app_name: self.app_name.clone(),
            entry_count: self.entries.len(),
            total_size_bytes: self.total_size_bytes(),
        }
    }

    pub fn total_size_bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|entry| entry.payload.size_bytes())
            .sum()
    }
}

/// Compact description of a backup, used for listing the quarantine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub id: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    pub entry_count: usize,
    pub total_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    UnsupportedVersion(u32),
    InvalidBackupId,
    EmptyBackup,
    InvalidTarget,
    DuplicateTarget,
    InvalidStoredPath,
    DuplicateStoredPath,
    InvalidHash,
    PayloadMismatch,
    UnsafeTarget,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported backup manifest version {version}")
            }
            Self::InvalidBackupId => formatter.write_str("the backup id is not valid"),
            Self::EmptyBackup => formatter.write_str("the backup has no entries"),
            Self::InvalidTarget => formatter.write_str("the backup target is not valid"),
            Self::DuplicateTarget => formatter.write_str("the backup repeats a target"),
            Self::InvalidStoredPath => formatter.write_str("a stored backup path is not valid"),
            Self::DuplicateStoredPath => formatter.write_str("two entries share a stored path"),
            Self::InvalidHash => formatter.write_str("a backup hash is not a SHA-256 hex digest"),
            Self::PayloadMismatch => formatter.write_str("a payload does not match its target"),
            Self::UnsafeTarget => formatter.write_str("the backup target is protected"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Validate the manifest structure and every stored path before trusting it.
pub fn validate_manifest(manifest: &BackupManifest) -> Result<(), ManifestError> {
    if manifest.version != BACKUP_MANIFEST_VERSION {
        return Err(ManifestError::UnsupportedVersion(manifest.version));
    }
    if !is_valid_backup_id(&manifest.id) {
        return Err(ManifestError::InvalidBackupId);
    }
    if manifest.entries.is_empty() {
        return Err(ManifestError::EmptyBackup);
    }
    let mut targets = BTreeSet::new();
    let mut stored_paths = BTreeSet::new();
    for entry in &manifest.entries {
        validate_target(&entry.target)?;
        if !targets.insert(entry.target.sort_key()) {
            return Err(ManifestError::DuplicateTarget);
        }
        validate_payload(&entry.target, &entry.payload)?;
        let paths: Vec<&str> = match &entry.payload {
            BackupPayload::File { stored_path, .. }
            | BackupPayload::Directory { stored_path, .. } => vec![stored_path.as_str()],
            BackupPayload::RegistryKey {
                export_path,
                metadata_path,
                ..
            }
            | BackupPayload::RegistryValue {
                export_path,
                metadata_path,
                ..
            } => vec![export_path.as_str(), metadata_path.as_str()],
        };
        for path in paths {
            if !stored_paths.insert(path.to_lowercase()) {
                return Err(ManifestError::DuplicateStoredPath);
            }
        }
    }
    Ok(())
}

/// Ensure a target may be moved into the quarantine under the current machine's safety rules.
pub fn validate_backup_target(
    target: &LeftoverTarget,
    locations: &SystemLocations,
) -> Result<(), ManifestError> {
    validate_target(target)?;
    if backup_target_protection_reason(target, locations).is_some() {
        return Err(ManifestError::UnsafeTarget);
    }
    Ok(())
}

/// Collapse duplicate and nested targets so a parent is not backed up twice.
pub fn normalize_backup_targets(targets: &[LeftoverTarget]) -> Vec<LeftoverTarget> {
    let unique: Vec<&LeftoverTarget> = targets.iter().fold(Vec::new(), |mut kept, target| {
        if !kept
            .iter()
            .any(|existing: &&LeftoverTarget| existing.sort_key() == target.sort_key())
        {
            kept.push(target);
        }
        kept
    });

    unique
        .iter()
        .copied()
        .filter(|target| !is_covered_by_another_target(target, &unique))
        .cloned()
        .collect()
}

fn is_covered_by_another_target(target: &LeftoverTarget, targets: &[&LeftoverTarget]) -> bool {
    match target {
        LeftoverTarget::FileSystem(path) => {
            let Ok(normalized) = NormalizedPath::parse(path) else {
                return false;
            };
            targets.iter().any(|other| {
                let LeftoverTarget::FileSystem(other_path) = other else {
                    return false;
                };
                NormalizedPath::parse(other_path)
                    .is_ok_and(|other| other.is_strict_ancestor_of(&normalized))
            })
        }
        LeftoverTarget::RegistryKey(key) => {
            let Some(normalized) = key.normalized_path() else {
                return false;
            };
            targets.iter().any(|other| {
                let LeftoverTarget::RegistryKey(other) = other else {
                    return false;
                };
                registry_keys_overlap(other, key)
                    && registry_path_cover(other.normalized_path(), &normalized, false)
            })
        }
        LeftoverTarget::RegistryValue { key, .. } => {
            let Some(normalized) = key.normalized_path() else {
                return false;
            };
            targets.iter().any(|other| {
                let LeftoverTarget::RegistryKey(other) = other else {
                    return false;
                };
                registry_keys_overlap(other, key)
                    && registry_path_cover(other.normalized_path(), &normalized, true)
            })
        }
    }
}

fn registry_keys_overlap(left: &RegistryKeyRef, right: &RegistryKeyRef) -> bool {
    left.hive == right.hive && left.view == right.view
}

fn registry_path_cover(candidate: Option<String>, target: &str, allow_equal: bool) -> bool {
    let Some(candidate) = candidate else {
        return false;
    };
    if candidate == target {
        return allow_equal;
    }
    target
        .strip_prefix(&candidate)
        .is_some_and(|rest| rest.starts_with('\\'))
}

pub fn is_valid_backup_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn is_valid_stored_path(value: &str) -> bool {
    if value.is_empty() || value.starts_with('/') || value.ends_with('/') {
        return false;
    }
    value.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment.len() <= 64
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    })
}

pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_target(target: &LeftoverTarget) -> Result<(), ManifestError> {
    match target {
        LeftoverTarget::FileSystem(path) => {
            let normalized =
                NormalizedPath::parse(path).map_err(|_| ManifestError::InvalidTarget)?;
            if normalized.is_filesystem_root() {
                return Err(ManifestError::InvalidTarget);
            }
            Ok(())
        }
        LeftoverTarget::RegistryKey(key) => validate_registry_key(key),
        LeftoverTarget::RegistryValue { key, name } => {
            validate_registry_key(key)?;
            if name.contains('\0') {
                return Err(ManifestError::InvalidTarget);
            }
            Ok(())
        }
    }
}

fn validate_registry_key(key: &RegistryKeyRef) -> Result<(), ManifestError> {
    let Some(normalized) = key.normalized_path() else {
        return Err(ManifestError::InvalidTarget);
    };
    if key.hive == RegistryHive::CurrentUser && normalized == "environment" {
        return Ok(());
    }
    if normalized.split('\\').count() < 2 {
        return Err(ManifestError::InvalidTarget);
    }
    Ok(())
}

fn validate_payload(target: &LeftoverTarget, payload: &BackupPayload) -> Result<(), ManifestError> {
    let hashes: Vec<&str> = match (target, payload) {
        (
            LeftoverTarget::FileSystem(_),
            BackupPayload::File {
                stored_path,
                sha256,
                ..
            },
        ) => {
            if !is_valid_stored_path(stored_path) {
                return Err(ManifestError::InvalidStoredPath);
            }
            vec![sha256.as_str()]
        }
        (
            LeftoverTarget::FileSystem(_),
            BackupPayload::Directory {
                stored_path,
                sha256,
                ..
            },
        ) => {
            if !is_valid_stored_path(stored_path) {
                return Err(ManifestError::InvalidStoredPath);
            }
            vec![sha256.as_str()]
        }
        (
            LeftoverTarget::RegistryKey(_),
            BackupPayload::RegistryKey {
                export_path,
                metadata_path,
                export_sha256,
                metadata_sha256,
                ..
            },
        ) => {
            if !is_valid_stored_path(export_path) || !is_valid_stored_path(metadata_path) {
                return Err(ManifestError::InvalidStoredPath);
            }
            vec![export_sha256.as_str(), metadata_sha256.as_str()]
        }
        (
            LeftoverTarget::RegistryValue { .. },
            BackupPayload::RegistryValue {
                export_path,
                metadata_path,
                export_sha256,
                metadata_sha256,
                ..
            },
        ) => {
            if !is_valid_stored_path(export_path) || !is_valid_stored_path(metadata_path) {
                return Err(ManifestError::InvalidStoredPath);
            }
            vec![export_sha256.as_str(), metadata_sha256.as_str()]
        }
        _ => return Err(ManifestError::PayloadMismatch),
    };
    if hashes.iter().any(|hash| !is_valid_sha256_hex(hash)) {
        return Err(ManifestError::InvalidHash);
    }
    Ok(())
}

const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;
const REG_DWORD: u32 = 4;

fn registry_root_name(hive: RegistryHive) -> &'static str {
    match hive {
        RegistryHive::CurrentUser => "HKEY_CURRENT_USER",
        RegistryHive::LocalMachine => "HKEY_LOCAL_MACHINE",
    }
}

fn full_registry_path(hive: RegistryHive, path: &str) -> String {
    let trimmed = path.trim_matches('\\');
    format!("{}\\{trimmed}", registry_root_name(hive))
}

/// Render a `.reg` text export for a captured registry key tree.
pub fn render_registry_key_export(backup: &RegistryKeyBackup) -> String {
    let mut output = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    write_key_section(backup, &mut output);
    output
}

/// Render a `.reg` text export that restores a single registry value.
pub fn render_registry_value_export(backup: &RegistryValueBackup) -> String {
    let mut output = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    output.push('[');
    output.push_str(&full_registry_path(backup.hive, &backup.path));
    output.push_str("]\r\n");
    output.push_str(&render_value_line(&backup.value));
    output.push_str("\r\n");
    output
}

fn write_key_section(key: &RegistryKeyBackup, output: &mut String) {
    output.push('[');
    output.push_str(&full_registry_path(key.hive, &key.path));
    output.push_str("]\r\n");
    let mut values: Vec<&RegistryValueRecord> = key.values.iter().collect();
    values.sort_by(|left, right| {
        (left.name.is_empty(), left.name.to_lowercase(), &left.name).cmp(&(
            right.name.is_empty(),
            right.name.to_lowercase(),
            &right.name,
        ))
    });
    for value in values {
        output.push_str(&render_value_line(value));
        output.push_str("\r\n");
    }
    output.push_str("\r\n");

    let mut subkeys: Vec<&RegistryKeyBackup> = key.subkeys.iter().collect();
    subkeys.sort_by(|left, right| {
        (left.path.to_lowercase(), &left.path).cmp(&(right.path.to_lowercase(), &right.path))
    });
    for subkey in subkeys {
        write_key_section(subkey, output);
    }
}

fn render_value_line(record: &RegistryValueRecord) -> String {
    let name = if record.name.is_empty() {
        "@".to_string()
    } else {
        format!("\"{}\"", escape_reg_string(&record.name))
    };
    let data = match record.value_type {
        REG_SZ => render_sz(&record.data),
        REG_DWORD if record.data.len() == 4 => format!(
            "dword:{:08x}",
            u32::from_le_bytes([
                record.data[0],
                record.data[1],
                record.data[2],
                record.data[3]
            ])
        ),
        REG_EXPAND_SZ | REG_DWORD => {
            format!("hex({}):{}", record.value_type, hex_list(&record.data))
        }
        0 | 3 => format!("hex:{}", hex_list(&record.data)),
        other => format!("hex({other}):{}", hex_list(&record.data)),
    };
    format!("{name}={data}")
}

fn render_sz(data: &[u8]) -> String {
    match decode_utf16_string(data) {
        Some(text) if !text.contains(['\r', '\n', '\0']) => {
            format!("\"{}\"", escape_reg_string(&text))
        }
        _ => format!("hex({REG_SZ}):{}", hex_list(data)),
    }
}

fn decode_utf16_string(data: &[u8]) -> Option<String> {
    if !data.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_le_bytes(chunk))
        .collect();
    let units = match units.last() {
        Some(0) => &units[..units.len() - 1],
        _ => &units[..],
    };
    String::from_utf16(units).ok()
}

fn escape_reg_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    escaped
}

fn hex_list(data: &[u8]) -> String {
    data.iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::hash::sha256_hex;
    use crate::leftover::{LeftoverSource, OwnershipEvidence, PathFacts, SystemLocations};

    fn hash(seed: &str) -> String {
        sha256_hex(seed.as_bytes())
    }

    fn fs_entry(path: &str, stored_path: &str, sha256: String) -> BackupEntry {
        BackupEntry {
            target: LeftoverTarget::FileSystem(PathBuf::from(path)),
            captured_at: 1_700_000_000,
            payload: BackupPayload::File {
                stored_path: stored_path.to_string(),
                size_bytes: 12,
                sha256,
                modified_unix: Some(1_699_999_000),
            },
        }
    }

    fn registry_key() -> RegistryKeyRef {
        RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        )
    }

    fn registry_entry() -> BackupEntry {
        BackupEntry {
            target: LeftoverTarget::RegistryKey(registry_key()),
            captured_at: 1_700_000_100,
            payload: BackupPayload::RegistryKey {
                export_path: "registry/0002.reg".to_string(),
                metadata_path: "registry/0002.json".to_string(),
                export_sha256: hash("reg"),
                metadata_sha256: hash("json"),
                size_bytes: 128,
                value_count: 2,
                subkey_count: 1,
            },
        }
    }

    fn valid_manifest() -> BackupManifest {
        let mut manifest = BackupManifest::new("1798112000-abcd1234", 1_700_000_000);
        manifest.app_id = Some("registry:hkcu:64:Contoso".to_string());
        manifest.app_name = Some("Contoso Editor".to_string());
        manifest.entries.push(fs_entry(
            r"C:\Program Files\Contoso",
            "files/0001",
            hash("a"),
        ));
        manifest.entries.push(registry_entry());
        manifest
    }

    #[test]
    fn validates_a_complete_manifest_and_summarizes_it() {
        let manifest = valid_manifest();
        validate_manifest(&manifest).expect("valid manifest");
        let summary = manifest.summary();
        assert_eq!(summary.entry_count, 2);
        assert_eq!(summary.total_size_bytes, 140);
        assert_eq!(summary.app_name.as_deref(), Some("Contoso Editor"));
        assert_eq!(manifest.total_size_bytes(), 140);
    }

    #[test]
    fn rejects_structural_manifest_errors() {
        let mut manifest = valid_manifest();
        manifest.version = 2;
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::UnsupportedVersion(2))
        );

        let mut manifest = valid_manifest();
        manifest.id = "../escape".to_string();
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidBackupId)
        );

        let mut manifest = valid_manifest();
        manifest.id = "..".to_string();
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidBackupId)
        );

        let mut manifest = valid_manifest();
        manifest.entries.clear();
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::EmptyBackup)
        );

        let mut manifest = valid_manifest();
        let duplicate = manifest.entries[0].clone();
        manifest.entries.push(duplicate);
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::DuplicateTarget)
        );
    }

    #[test]
    fn rejects_unsafe_targets_paths_and_hashes() {
        let mut manifest = valid_manifest();
        manifest.entries[0].target = LeftoverTarget::FileSystem(PathBuf::from(r"C:\"));
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidTarget)
        );

        let mut manifest = valid_manifest();
        manifest.entries[1].target = LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            "Software",
        ));
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidTarget)
        );

        let mut manifest = valid_manifest();
        if let BackupPayload::File { stored_path, .. } = &mut manifest.entries[0].payload {
            *stored_path = "../outside".to_string();
        }
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidStoredPath)
        );

        let mut manifest = valid_manifest();
        if let BackupPayload::File { stored_path, .. } = &mut manifest.entries[0].payload {
            *stored_path = "files\\0001".to_string();
        }
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidStoredPath)
        );

        let mut manifest = valid_manifest();
        if let BackupPayload::File { sha256, .. } = &mut manifest.entries[0].payload {
            *sha256 = "not-a-hash".to_string();
        }
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::InvalidHash)
        );

        let mut manifest = valid_manifest();
        manifest.entries[0].payload = BackupPayload::File {
            stored_path: "registry/0002.reg".to_string(),
            size_bytes: 1,
            sha256: hash("x"),
            modified_unix: None,
        };
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::DuplicateStoredPath)
        );

        let mut manifest = valid_manifest();
        manifest.entries[0].payload = registry_entry().payload;
        assert_eq!(
            validate_manifest(&manifest),
            Err(ManifestError::PayloadMismatch)
        );
    }

    #[test]
    fn directory_tree_digest_is_order_independent_and_sensitive() {
        let file = TreeItem {
            relative_path: "bin/app.exe".to_string(),
            kind: BackupFileKind::File,
            size_bytes: 3,
            sha256: Some([1; 32]),
        };
        let empty_dir = TreeItem {
            relative_path: "empty".to_string(),
            kind: BackupFileKind::Directory,
            size_bytes: 0,
            sha256: None,
        };
        let digest = directory_tree_digest(&[file.clone(), empty_dir.clone()]);
        assert_eq!(
            directory_tree_digest(&[empty_dir.clone(), file.clone()]),
            digest
        );
        assert_eq!(digest.len(), 64);
        assert_eq!(directory_tree_digest(&[]), sha256_hex(b""));

        let mut changed = file.clone();
        changed.size_bytes = 4;
        assert_ne!(directory_tree_digest(&[changed, empty_dir.clone()]), digest);

        let renamed = TreeItem {
            relative_path: "bin/app2.exe".to_string(),
            ..file
        };
        assert_ne!(directory_tree_digest(&[renamed, empty_dir.clone()]), digest);
        assert_ne!(
            directory_tree_digest(&[]),
            directory_tree_digest(&[empty_dir])
        );
    }

    #[test]
    fn renders_key_export_with_common_value_types() {
        let utf16 = |text: &str| -> Vec<u8> {
            text.encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect()
        };
        let key = RegistryKeyBackup {
            hive: RegistryHive::CurrentUser,
            view: RegistryView::Registry64,
            path: r"Software\Contoso".to_string(),
            values: vec![
                RegistryValueRecord {
                    name: "Path".to_string(),
                    value_type: REG_EXPAND_SZ,
                    data: utf16(r"%LOCALAPPDATA%\Contoso"),
                },
                RegistryValueRecord {
                    name: String::new(),
                    value_type: REG_SZ,
                    data: utf16("Contoso \"Editor\""),
                },
                RegistryValueRecord {
                    name: "Count".to_string(),
                    value_type: REG_DWORD,
                    data: 42u32.to_le_bytes().to_vec(),
                },
                RegistryValueRecord {
                    name: "Blob".to_string(),
                    value_type: 3,
                    data: vec![0x01, 0xab, 0xff],
                },
            ],
            subkeys: vec![RegistryKeyBackup {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                path: r"Software\Contoso\Settings".to_string(),
                values: vec![RegistryValueRecord {
                    name: "Mode".to_string(),
                    value_type: REG_SZ,
                    data: utf16("test"),
                }],
                subkeys: Vec::new(),
            }],
        };

        let text = render_registry_key_export(&key);

        assert!(text.starts_with("Windows Registry Editor Version 5.00\r\n\r\n"));
        assert!(text.contains("[HKEY_CURRENT_USER\\Software\\Contoso]\r\n"));
        assert!(text.contains("@=\"Contoso \\\"Editor\\\"\"\r\n"));
        assert!(text.contains("\"Count\"=dword:0000002a\r\n"));
        assert!(text.contains("\"Blob\"=hex:01,ab,ff\r\n"));
        assert!(text.contains("\"Path\"=hex(2):25,00,4c,00"));
        assert!(text.contains("[HKEY_CURRENT_USER\\Software\\Contoso\\Settings]\r\n"));
        assert!(text.contains("\"Mode\"=\"test\"\r\n"));
        assert_eq!(key.value_count(), 5);
        assert_eq!(key.subkey_count(), 1);
    }

    #[test]
    fn renders_value_export_for_a_single_startup_value() {
        let backup = RegistryValueBackup {
            hive: RegistryHive::CurrentUser,
            view: RegistryView::Registry64,
            path: r"Software\Microsoft\Windows\CurrentVersion\Run".to_string(),
            value: RegistryValueRecord {
                name: "Contoso".to_string(),
                value_type: REG_SZ,
                data: "\"C:\\Contoso\\app.exe\""
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            },
        };
        let text = render_registry_value_export(&backup);
        assert!(text.contains(
            "[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run]\r\n"
        ));
        assert!(text.contains("\"Contoso\"=\"\\\"C:\\\\Contoso\\\\app.exe\\\"\"\r\n"));
        assert_eq!(text.matches('[').count(), 1);
    }

    #[test]
    fn normalizes_nested_and_duplicate_backup_targets() {
        let parent = LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso"));
        let child =
            LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso\nested\cache"));
        let duplicate = LeftoverTarget::FileSystem(PathBuf::from(r"c:\program files\contoso\"));
        let other = LeftoverTarget::FileSystem(PathBuf::from(r"C:\ProgramData\Contoso"));
        let key = LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso",
        ));
        let subkey = LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso\Settings",
        ));
        let value = LeftoverTarget::RegistryValue {
            key: RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Contoso",
            ),
            name: "Mode".to_string(),
        };
        let other_value = LeftoverTarget::RegistryValue {
            key: RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                r"Software\Other\Settings",
            ),
            name: "Theme".to_string(),
        };

        let normalized = normalize_backup_targets(&[
            child,
            other.clone(),
            key.clone(),
            value,
            parent.clone(),
            duplicate,
            subkey,
            other_value.clone(),
        ]);

        assert!(normalized.contains(&parent));
        assert!(normalized.contains(&other));
        assert!(normalized.contains(&key));
        assert!(normalized.contains(&other_value));
        assert_eq!(normalized.len(), 4);
    }

    #[test]
    fn rejects_targets_protected_by_system_locations() {
        let locations = SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            user_profile: Some(PathBuf::from(r"C:\Users\Contoso")),
            ..SystemLocations::default()
        };
        let fs = |path: &str| LeftoverTarget::FileSystem(PathBuf::from(path));
        let key = |path: &str| {
            LeftoverTarget::RegistryKey(RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                path,
            ))
        };
        let value = |path: &str, name: &str| LeftoverTarget::RegistryValue {
            key: RegistryKeyRef::new(RegistryHive::CurrentUser, RegistryView::Registry64, path),
            name: name.to_string(),
        };

        assert_eq!(
            validate_backup_target(&fs(r"C:\Windows\System32\Contoso"), &locations),
            Err(ManifestError::UnsafeTarget)
        );
        assert_eq!(
            validate_backup_target(
                &fs(r"C:\Users\Contoso\AppData\Local\unis\backups\old"),
                &locations
            ),
            Err(ManifestError::UnsafeTarget)
        );
        assert!(
            validate_backup_target(&fs(r"C:\Users\Contoso\AppData\Local\Contoso"), &locations)
                .is_ok()
        );

        let uninstall_root = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
        assert_eq!(
            validate_backup_target(&key(uninstall_root), &locations),
            Err(ManifestError::UnsafeTarget)
        );
        assert!(
            validate_backup_target(
                &key(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso"),
                &locations
            )
            .is_ok()
        );
        let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
        assert_eq!(
            validate_backup_target(&key(run), &locations),
            Err(ManifestError::UnsafeTarget)
        );
        assert!(validate_backup_target(&value(run, "Contoso"), &locations).is_ok());
        assert_eq!(
            validate_backup_target(&value(run, ""), &locations),
            Err(ManifestError::UnsafeTarget)
        );
        assert!(validate_backup_target(&value("Environment", "Path"), &locations).is_ok());
        assert_eq!(
            validate_backup_target(&value("Environment", "TEMP"), &locations),
            Err(ManifestError::UnsafeTarget)
        );
        assert_eq!(
            validate_backup_target(&key("Environment"), &locations),
            Err(ManifestError::UnsafeTarget)
        );
    }

    #[test]
    fn round_trips_manifest_and_all_target_variants_through_json() {
        let mut manifest = valid_manifest();
        manifest.entries.push(BackupEntry {
            target: LeftoverTarget::RegistryValue {
                key: registry_key(),
                name: "Mode".to_string(),
            },
            captured_at: 1_700_000_200,
            payload: BackupPayload::RegistryValue {
                export_path: "registry/0003.reg".to_string(),
                metadata_path: "registry/0003.json".to_string(),
                export_sha256: hash("value-reg"),
                metadata_sha256: hash("value-json"),
                size_bytes: 64,
            },
        });
        let bytes = serde_json::to_vec(&manifest).expect("serialize manifest");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json value");
        assert_eq!(value["entries"][0]["target"]["kind"], "file_system");
        assert!(value["entries"][0]["target"]["path"].is_string());

        let decoded: BackupManifest = serde_json::from_slice(&bytes).expect("deserialize");
        assert_eq!(decoded, manifest);
        validate_manifest(&decoded).expect("valid decoded manifest");
    }

    #[test]
    fn round_trips_leftover_candidates_through_json() {
        let candidate = crate::leftover::LeftoverCandidate::filesystem(
            r"C:\ProgramData\Contoso",
            LeftoverSource::ApplicationData,
            OwnershipEvidence::NameMatch,
            PathFacts::default(),
        );
        let bytes = serde_json::to_vec(&candidate).expect("serialize candidate");
        let decoded: crate::leftover::LeftoverCandidate =
            serde_json::from_slice(&bytes).expect("deserialize candidate");
        assert_eq!(decoded, candidate);
    }
}
