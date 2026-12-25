//! Read-only filesystem and registry snapshots together with pure diffing.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{NormalizedPath, RegistryHive, RegistryView};

/// Normalize a registry key path for case-insensitive comparisons.
pub fn normalize_registry_path(path: &str) -> Option<String> {
    if path.is_empty() || path.contains(['\0', '/']) {
        return None;
    }
    let mut components = Vec::new();
    for component in path.split('\\').filter(|part| !part.is_empty()) {
        if component == "." || component == ".." {
            return None;
        }
        components.push(component.to_lowercase());
    }
    (!components.is_empty()).then(|| components.join("\\"))
}

/// A registry key identified by hive, view and relative path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RegistryKeyRef {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub path: String,
}

impl RegistryKeyRef {
    pub fn new(hive: RegistryHive, view: RegistryView, path: impl Into<String>) -> Self {
        Self {
            hive,
            view,
            path: path.into(),
        }
    }

    pub fn normalized_path(&self) -> Option<String> {
        normalize_registry_path(&self.path)
    }

    pub fn key_id(&self) -> Option<String> {
        registry_key_id(self.hive, self.view, &self.path)
    }

    pub fn value_id(&self, value_name: &str) -> Option<String> {
        registry_value_id(self.hive, self.view, &self.path, value_name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemKind {
    File,
    Directory,
}

/// UTC timestamp used in deterministic snapshot comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTimestamp {
    pub seconds: u64,
    pub nanos: u32,
}

/// Metadata observed for one filesystem path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemSnapshotEntry {
    pub path: PathBuf,
    pub normalized_path: NormalizedPath,
    pub kind: FilesystemKind,
    pub size: u64,
    pub modified: Option<SnapshotTimestamp>,
    pub reparse_point: bool,
}

impl FilesystemSnapshotEntry {
    pub fn same_state(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.size == other.size
            && self.modified == other.modified
            && self.reparse_point == other.reparse_point
    }
}

/// One registry key or value observed in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegistrySnapshotEntry {
    Key {
        hive: RegistryHive,
        view: RegistryView,
        path: String,
    },
    Value {
        hive: RegistryHive,
        view: RegistryView,
        path: String,
        name: String,
        value_type: u32,
        data: Vec<u8>,
    },
}

impl RegistrySnapshotEntry {
    pub fn key(hive: RegistryHive, view: RegistryView, path: impl Into<String>) -> Self {
        Self::Key {
            hive,
            view,
            path: path.into(),
        }
    }

    pub fn value(
        hive: RegistryHive,
        view: RegistryView,
        path: impl Into<String>,
        name: impl Into<String>,
        value_type: u32,
        data: Vec<u8>,
    ) -> Self {
        Self::Value {
            hive,
            view,
            path: path.into(),
            name: name.into(),
            value_type,
            data,
        }
    }

    pub fn id(&self) -> Option<String> {
        match self {
            Self::Key { hive, view, path } => registry_key_id(*hive, *view, path),
            Self::Value {
                hive,
                view,
                path,
                name,
                ..
            } => registry_value_id(*hive, *view, path, name),
        }
    }

    pub fn is_key(&self) -> bool {
        matches!(self, Self::Key { .. })
    }
}

/// An immutable observation of selected filesystem and registry locations.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UninstallSnapshot {
    #[serde(default)]
    pub files: BTreeMap<NormalizedPath, FilesystemSnapshotEntry>,
    #[serde(default)]
    pub registry: BTreeMap<String, RegistrySnapshotEntry>,
}

/// Difference between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub added_files: Vec<FilesystemSnapshotEntry>,
    pub removed_files: Vec<FilesystemSnapshotEntry>,
    pub changed_files: Vec<ChangedFilesystemEntry>,
    pub added_registry: Vec<RegistrySnapshotEntry>,
    pub removed_registry: Vec<RegistrySnapshotEntry>,
    pub changed_registry: Vec<ChangedRegistryEntry>,
}

impl SnapshotDiff {
    pub fn added_count(&self) -> usize {
        self.added_files.len() + self.added_registry.len()
    }

    pub fn removed_count(&self) -> usize {
        self.removed_files.len() + self.removed_registry.len()
    }

    pub fn changed_count(&self) -> usize {
        self.changed_files.len() + self.changed_registry.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFilesystemEntry {
    pub before: FilesystemSnapshotEntry,
    pub after: FilesystemSnapshotEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedRegistryEntry {
    pub id: String,
    pub before: RegistrySnapshotEntry,
    pub after: RegistrySnapshotEntry,
}

/// Compute added, removed and changed items in deterministic key order.
pub fn diff_snapshots(before: &UninstallSnapshot, after: &UninstallSnapshot) -> SnapshotDiff {
    let mut diff = SnapshotDiff::default();

    for (key, after_entry) in &after.files {
        match before.files.get(key) {
            None => diff.added_files.push(after_entry.clone()),
            Some(before_entry) if !before_entry.same_state(after_entry) => {
                diff.changed_files.push(ChangedFilesystemEntry {
                    before: before_entry.clone(),
                    after: after_entry.clone(),
                });
            }
            Some(_) => {}
        }
    }
    for (key, before_entry) in &before.files {
        if !after.files.contains_key(key) {
            diff.removed_files.push(before_entry.clone());
        }
    }

    for (id, after_entry) in &after.registry {
        match before.registry.get(id) {
            None => diff.added_registry.push(after_entry.clone()),
            Some(before_entry) if before_entry != after_entry => {
                diff.changed_registry.push(ChangedRegistryEntry {
                    id: id.clone(),
                    before: before_entry.clone(),
                    after: after_entry.clone(),
                });
            }
            Some(_) => {}
        }
    }
    for (id, before_entry) in &before.registry {
        if !after.registry.contains_key(id) {
            diff.removed_registry.push(before_entry.clone());
        }
    }

    diff
}

fn registry_key_id(hive: RegistryHive, view: RegistryView, path: &str) -> Option<String> {
    let normalized = normalize_registry_path(path)?;
    Some(format!(
        "{}:{}:key:{normalized}",
        hive_slug(hive),
        view_slug(view)
    ))
}

fn registry_value_id(
    hive: RegistryHive,
    view: RegistryView,
    path: &str,
    name: &str,
) -> Option<String> {
    let normalized = normalize_registry_path(path)?;
    Some(format!(
        "{}:{}:value:{}:{normalized}:{}",
        hive_slug(hive),
        view_slug(view),
        normalized.len(),
        name.to_lowercase()
    ))
}

fn hive_slug(hive: RegistryHive) -> &'static str {
    match hive {
        RegistryHive::CurrentUser => "hkcu",
        RegistryHive::LocalMachine => "hklm",
    }
}

fn view_slug(view: RegistryView) -> &'static str {
    match view {
        RegistryView::Registry64 => "64",
        RegistryView::Registry32 => "32",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64, modified: u64) -> FilesystemSnapshotEntry {
        FilesystemSnapshotEntry {
            path: PathBuf::from(path),
            normalized_path: NormalizedPath::parse_str(path).expect("valid path"),
            kind: FilesystemKind::File,
            size,
            modified: Some(SnapshotTimestamp {
                seconds: modified,
                nanos: 0,
            }),
            reparse_point: false,
        }
    }

    #[test]
    fn normalizes_registry_paths_and_rejects_traversal() {
        assert_eq!(
            normalize_registry_path(r"\Software\Microsoft\Windows\\CurrentVersion\Uninstall\\"),
            Some(r"software\microsoft\windows\currentversion\uninstall".to_string())
        );
        assert_eq!(normalize_registry_path(r"Software/Microsoft/Windows"), None);
        assert_eq!(normalize_registry_path(r"Software\..\Windows"), None);
        assert_eq!(normalize_registry_path(r"Software\.\Contoso"), None);
        assert_eq!(normalize_registry_path(""), None);
        assert_eq!(normalize_registry_path("\\"), None);
    }

    #[test]
    fn diffs_filesystem_entries_deterministically() {
        let unchanged = file(r"C:\Apps\Contoso\same.txt", 10, 1);
        let removed = file(r"C:\Apps\Contoso\removed.txt", 5, 1);
        let changed_before = file(r"C:\Apps\Contoso\changed.txt", 5, 1);
        let changed_after = file(r"C:\Apps\Contoso\changed.txt", 8, 2);
        let added = file(r"C:\Apps\Contoso\added.txt", 3, 2);

        let mut before = UninstallSnapshot::default();
        for entry in [&unchanged, &removed, &changed_before] {
            before
                .files
                .insert(entry.normalized_path.clone(), entry.clone());
        }
        let mut after = UninstallSnapshot::default();
        for entry in [&unchanged, &changed_after, &added] {
            after
                .files
                .insert(entry.normalized_path.clone(), entry.clone());
        }

        let diff = diff_snapshots(&before, &after);

        assert_eq!(diff.added_files, [added]);
        assert_eq!(diff.removed_files, [removed]);
        assert_eq!(diff.changed_files.len(), 1);
        assert_eq!(diff.changed_files[0].before.size, 5);
        assert_eq!(diff.changed_files[0].after.size, 8);
        assert_eq!(diff.added_count(), 1);
        assert_eq!(diff.removed_count(), 1);
        assert_eq!(diff.changed_count(), 1);
    }

    #[test]
    fn diffs_registry_keys_and_values() {
        let key_path = r"Software\Contoso\App";
        let removed = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Contoso\Old",
        );
        let changed_before = RegistrySnapshotEntry::value(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            key_path,
            "Version",
            1,
            b"1.0".to_vec(),
        );
        let changed_after = RegistrySnapshotEntry::value(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            key_path,
            "version",
            1,
            b"2.0".to_vec(),
        );
        let added = RegistrySnapshotEntry::key(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            key_path,
        );

        let mut before = UninstallSnapshot::default();
        for entry in [&removed, &changed_before] {
            before
                .registry
                .insert(entry.id().expect("id"), entry.clone());
        }
        let mut after = UninstallSnapshot::default();
        for entry in [&added, &changed_after] {
            after
                .registry
                .insert(entry.id().expect("id"), entry.clone());
        }

        let diff = diff_snapshots(&before, &after);

        assert_eq!(diff.added_registry, [added]);
        assert_eq!(diff.removed_registry, [removed]);
        assert_eq!(diff.changed_registry.len(), 1);
        assert_eq!(diff.changed_registry[0].after.id(), changed_after.id());
        assert_eq!(diff.added_count(), 1);
        assert_eq!(diff.removed_count(), 1);
        assert_eq!(diff.changed_count(), 1);
    }
}
