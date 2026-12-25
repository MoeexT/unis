//! Read-only filesystem and registry snapshot capture for Windows.

use unis_core::{SnapshotPlan, UninstallSnapshot};

use crate::PlatformError;

/// Bounded capture so an accidentally broad snapshot cannot run indefinitely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub max_file_entries: usize,
    pub max_file_depth: usize,
    pub max_registry_entries: usize,
    pub max_registry_depth: usize,
    pub max_registry_value_bytes: usize,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_file_entries: 100_000,
            max_file_depth: 64,
            max_registry_entries: 20_000,
            max_registry_depth: 32,
            max_registry_value_bytes: 1024 * 1024,
        }
    }
}

/// Captures the locations selected by a snapshot plan.
pub trait SnapshotSource {
    fn capture(&self, plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError>;
}

/// The real Windows snapshot implementation.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsSnapshotSource {
    limits: SnapshotLimits,
}

impl WindowsSnapshotSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(limits: SnapshotLimits) -> Self {
        Self { limits }
    }
}

impl SnapshotSource for WindowsSnapshotSource {
    fn capture(&self, plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError> {
        system::capture(plan, self.limits)
    }
}

#[cfg(windows)]
mod system {
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    use unis_core::{
        FilesystemKind, FilesystemSnapshotEntry, NormalizedPath, RegistryHive, RegistryKeyRef,
        RegistrySnapshotEntry, RegistryView, SnapshotPlan, SnapshotTimestamp, UninstallSnapshot,
        normalize_registry_path,
    };
    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
        ERROR_SUCCESS, WIN32_ERROR,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::SnapshotLimits;
    use crate::PlatformError;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const KEY_NAME_CHARS: usize = 256;
    const MAX_VALUE_NAME_CHARS: usize = 32_768;

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful registry open and is
            // not used again after this drop.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    struct CaptureState {
        limits: SnapshotLimits,
        file_entries: usize,
        registry_entries: usize,
    }

    pub fn capture(
        plan: &SnapshotPlan,
        limits: SnapshotLimits,
    ) -> Result<UninstallSnapshot, PlatformError> {
        let mut snapshot = UninstallSnapshot::default();
        let mut state = CaptureState {
            limits,
            file_entries: 0,
            registry_entries: 0,
        };

        for root in &plan.paths {
            let normalized = NormalizedPath::parse(&root.path)
                .map_err(|_| PlatformError::SnapshotInvalidRoot)?;
            if normalized.is_filesystem_root() {
                return Err(PlatformError::SnapshotInvalidRoot);
            }
            capture_path(&root.path, 0, &mut snapshot, &mut state)?;
        }
        for root in &plan.registry {
            let normalized = root
                .key
                .normalized_path()
                .ok_or(PlatformError::SnapshotInvalidRoot)?;
            capture_registry_root(&root.key, &normalized, &mut snapshot, &mut state)?;
        }
        for root in &plan.registry_values {
            let key_entry =
                RegistrySnapshotEntry::key(root.key.hive, root.key.view, root.key.path.clone());
            let key_id = key_entry.id().ok_or(PlatformError::SnapshotInvalidRoot)?;
            if snapshot.registry.contains_key(&key_id) {
                continue;
            }
            let normalized = root
                .key
                .normalized_path()
                .ok_or(PlatformError::SnapshotInvalidRoot)?;
            capture_registry_root(&root.key, &normalized, &mut snapshot, &mut state)?;
        }
        Ok(snapshot)
    }

    fn capture_path(
        path: &Path,
        depth: usize,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
    ) -> Result<bool, PlatformError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(PlatformError::SnapshotIo),
        };
        if state.file_entries >= state.limits.max_file_entries {
            return Err(PlatformError::SnapshotTooLarge);
        }
        let normalized =
            NormalizedPath::parse(path).map_err(|_| PlatformError::SnapshotInvalidData)?;
        let kind = if metadata.is_dir() {
            FilesystemKind::Directory
        } else {
            FilesystemKind::File
        };
        let reparse_point = is_reparse_point(&metadata);
        let modified = metadata.modified().ok().and_then(snapshot_timestamp);
        state.file_entries += 1;
        snapshot.files.insert(
            normalized.clone(),
            FilesystemSnapshotEntry {
                path: path.to_path_buf(),
                normalized_path: normalized,
                kind,
                size: metadata.len(),
                modified,
                reparse_point,
            },
        );

        if kind == FilesystemKind::Directory && !reparse_point {
            let mut children = fs::read_dir(path)
                .map_err(|_| PlatformError::SnapshotIo)?
                .map(|entry| {
                    entry
                        .map(|entry| entry.path())
                        .map_err(|_| PlatformError::SnapshotIo)
                })
                .collect::<Result<Vec<_>, _>>()?;
            children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
            if !children.is_empty() && depth >= state.limits.max_file_depth {
                return Err(PlatformError::SnapshotTooLarge);
            }
            for child in children {
                capture_path(&child, depth + 1, snapshot, state)?;
            }
        }
        Ok(true)
    }

    fn snapshot_timestamp(time: SystemTime) -> Option<SnapshotTimestamp> {
        time.duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| SnapshotTimestamp {
                seconds: duration.as_secs(),
                nanos: duration.subsec_nanos(),
            })
    }

    fn is_reparse_point(metadata: &fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;

        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn registry_error(key: &str, code: WIN32_ERROR) -> PlatformError {
        PlatformError::Registry {
            key: key.to_string(),
            code: code.0,
        }
    }

    fn hive_root(hive: RegistryHive) -> HKEY {
        match hive {
            RegistryHive::CurrentUser => HKEY_CURRENT_USER,
            RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
        }
    }

    fn view_access(view: RegistryView) -> windows::Win32::System::Registry::REG_SAM_FLAGS {
        match view {
            RegistryView::Registry64 => KEY_READ | KEY_WOW64_64KEY,
            RegistryView::Registry32 => KEY_READ | KEY_WOW64_32KEY,
        }
    }

    fn capture_registry_root(
        key: &RegistryKeyRef,
        normalized: &str,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
    ) -> Result<(), PlatformError> {
        let path = wide(&key.path);
        let mut handle = HKEY::default();
        // SAFETY: `path` is NUL-terminated, `handle` is a valid out pointer and
        // the predefined root handle remains valid for this call.
        let code = unsafe {
            RegOpenKeyExW(
                hive_root(key.hive),
                PCWSTR(path.as_ptr()),
                None,
                view_access(key.view),
                &raw mut handle,
            )
        };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(());
        }
        if code != ERROR_SUCCESS {
            return Err(registry_error(normalized, code));
        }
        let owned = OwnedKey(handle);
        capture_registry_key(&owned, key.hive, key.view, &key.path, 0, snapshot, state)
    }

    fn capture_registry_key(
        key: &OwnedKey,
        hive: RegistryHive,
        view: RegistryView,
        path: &str,
        depth: usize,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
    ) -> Result<(), PlatformError> {
        let normalized = normalize_registry_path(path).ok_or(PlatformError::SnapshotInvalidData)?;
        if state.registry_entries >= state.limits.max_registry_entries {
            return Err(PlatformError::SnapshotTooLarge);
        }
        let key_entry = RegistrySnapshotEntry::key(hive, view, path.to_string());
        let key_id = key_entry.id().ok_or(PlatformError::SnapshotInvalidData)?;
        state.registry_entries += 1;
        snapshot.registry.insert(key_id, key_entry);

        for name in enumerate_value_names(key, &normalized)? {
            let (value_type, data) = read_value(key, &name, &normalized, state)?;
            let entry =
                RegistrySnapshotEntry::value(hive, view, path.to_string(), name, value_type, data);
            let id = entry.id().ok_or(PlatformError::SnapshotInvalidData)?;
            if state.registry_entries >= state.limits.max_registry_entries {
                return Err(PlatformError::SnapshotTooLarge);
            }
            state.registry_entries += 1;
            snapshot.registry.insert(id, entry);
        }

        let subkeys = enumerate_subkey_names(key, &normalized)?;
        if !subkeys.is_empty() && depth >= state.limits.max_registry_depth {
            return Err(PlatformError::SnapshotTooLarge);
        }
        for name in subkeys {
            if name.contains(['\\', '/', '\0']) {
                return Err(PlatformError::SnapshotInvalidData);
            }
            let child = open_subkey(key, &name, &normalized)?;
            let child_path = format!(r"{path}\{name}");
            capture_registry_key(&child, hive, view, &child_path, depth + 1, snapshot, state)?;
        }
        Ok(())
    }

    fn enumerate_value_names(
        key: &OwnedKey,
        key_label: &str,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = vec![0u16; 16_384];
        let mut index = 0u32;
        loop {
            let mut length = buffer.len() as u32;
            // SAFETY: `buffer` has `length` UTF-16 slots and the value data
            // pointers are null because only the name is requested.
            let code = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if code == ERROR_SUCCESS {
                let name = String::from_utf16(&buffer[..length as usize])
                    .map_err(|_| PlatformError::SnapshotInvalidData)?;
                names.push(name);
                index += 1;
            } else if code == ERROR_MORE_DATA {
                let required = length as usize + 1;
                if required > MAX_VALUE_NAME_CHARS || required <= buffer.len() {
                    return Err(PlatformError::SnapshotInvalidData);
                }
                buffer.resize(required, 0);
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(registry_error(key_label, code));
            }
        }
        Ok(names)
    }

    fn enumerate_subkey_names(
        key: &OwnedKey,
        key_label: &str,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_CHARS];
        let mut index = 0u32;
        loop {
            let mut length = KEY_NAME_CHARS as u32;
            // SAFETY: `buffer` is valid for `length` UTF-16 slots and every
            // optional pointer is null.
            let code = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if code == ERROR_SUCCESS {
                let name = String::from_utf16(&buffer[..length as usize])
                    .map_err(|_| PlatformError::SnapshotInvalidData)?;
                names.push(name);
                index += 1;
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(registry_error(key_label, code));
            }
        }
        Ok(names)
    }

    fn open_subkey(
        parent: &OwnedKey,
        name: &str,
        key_label: &str,
    ) -> Result<OwnedKey, PlatformError> {
        let path = wide(name);
        let mut handle = HKEY::default();
        // SAFETY: `path` is NUL-terminated, `parent` is open for reading and
        // `handle` is a valid out pointer.
        let code = unsafe {
            RegOpenKeyExW(
                parent.0,
                PCWSTR(path.as_ptr()),
                None,
                KEY_READ,
                &raw mut handle,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(registry_error(key_label, code));
        }
        Ok(OwnedKey(handle))
    }

    fn read_value(
        key: &OwnedKey,
        name: &str,
        key_label: &str,
        state: &CaptureState,
    ) -> Result<(u32, Vec<u8>), PlatformError> {
        let name_wide = wide(name);
        let mut value_type = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        // SAFETY: `name_wide` is NUL-terminated and the output pointers are
        // valid; a null data pointer asks the API for the required size.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name_wide.as_ptr()),
                None,
                Some(&raw mut value_type),
                None,
                Some(&raw mut size),
            )
        };
        if code != ERROR_SUCCESS {
            return Err(registry_error(key_label, code));
        }
        let byte_length = size as usize;
        if byte_length > state.limits.max_registry_value_bytes {
            return Err(PlatformError::SnapshotTooLarge);
        }
        let mut data = vec![0u8; byte_length];
        if byte_length > 0 {
            let mut actual = size;
            // SAFETY: `data` has `actual` writable bytes and the value name is
            // NUL-terminated.
            let code = unsafe {
                RegQueryValueExW(
                    key.0,
                    PCWSTR(name_wide.as_ptr()),
                    None,
                    Some(&raw mut value_type),
                    Some(data.as_mut_ptr()),
                    Some(&raw mut actual),
                )
            };
            if code != ERROR_SUCCESS {
                return Err(registry_error(key_label, code));
            }
            if actual as usize > data.len() {
                return Err(PlatformError::SnapshotInvalidData);
            }
            data.truncate(actual as usize);
        }
        Ok((value_type.0, data))
    }
}

#[cfg(not(windows))]
mod system {
    use unis_core::{SnapshotPlan, UninstallSnapshot};

    use super::SnapshotLimits;
    use crate::PlatformError;

    pub fn capture(
        _plan: &SnapshotPlan,
        _limits: SnapshotLimits,
    ) -> Result<UninstallSnapshot, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::process::Stdio;

    use tempfile::tempdir;
    use unis_core::{
        FilesystemKind, LeftoverSource, OwnershipEvidence, PathSnapshotRoot, RegistryHive,
        RegistryKeyRef, RegistrySnapshotEntry, RegistrySnapshotRoot, RegistryView, SnapshotPlan,
    };

    use super::{SnapshotLimits, SnapshotSource, WindowsSnapshotSource};
    use crate::PlatformError;

    fn path_plan(path: &Path) -> SnapshotPlan {
        SnapshotPlan {
            paths: vec![
                PathSnapshotRoot::new(
                    path,
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                )
                .expect("valid root"),
            ],
            registry: Vec::new(),
            registry_values: Vec::new(),
        }
    }

    #[test]
    fn captures_nested_files_without_modifying_them() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("Contoso");
        fs::create_dir_all(root.join("data")).expect("fixture dirs");
        fs::write(root.join("app.exe"), b"binary").expect("fixture exe");
        fs::write(root.join("data").join("config.ini"), b"mode=test").expect("fixture config");

        let snapshot = WindowsSnapshotSource::new()
            .capture(&path_plan(&root))
            .expect("snapshot");

        assert_eq!(snapshot.files.len(), 4);
        let exe = snapshot
            .files
            .values()
            .find(|entry| entry.path.file_name().is_some_and(|name| name == "app.exe"))
            .expect("app entry");
        assert_eq!(exe.kind, FilesystemKind::File);
        assert_eq!(exe.size, 6);
        assert!(!exe.reparse_point);
        assert_eq!(fs::read(root.join("app.exe")).expect("read"), b"binary");
        assert_eq!(
            fs::read(root.join("data").join("config.ini")).expect("read"),
            b"mode=test"
        );
    }

    #[test]
    fn skips_missing_roots_and_rejects_filesystem_roots() {
        let dir = tempdir().expect("temp dir");
        let missing = dir.path().join("Missing");
        let snapshot = WindowsSnapshotSource::new()
            .capture(&path_plan(&missing))
            .expect("missing root is empty");
        assert!(snapshot.files.is_empty());

        let root_plan = path_plan(Path::new(r"C:\"));
        assert!(matches!(
            WindowsSnapshotSource::new().capture(&root_plan),
            Err(PlatformError::SnapshotInvalidRoot)
        ));
    }

    #[test]
    fn enforces_entry_and_depth_limits() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("Contoso");
        fs::create_dir_all(root.join("nested")).expect("fixture dirs");
        fs::write(root.join("one.txt"), b"1").expect("fixture");
        fs::write(root.join("nested").join("two.txt"), b"2").expect("fixture");

        let limited = WindowsSnapshotSource::with_limits(SnapshotLimits {
            max_file_entries: 2,
            ..SnapshotLimits::default()
        });
        assert!(matches!(
            limited.capture(&path_plan(&root)),
            Err(PlatformError::SnapshotTooLarge)
        ));

        let shallow = WindowsSnapshotSource::with_limits(SnapshotLimits {
            max_file_depth: 0,
            ..SnapshotLimits::default()
        });
        assert!(matches!(
            shallow.capture(&path_plan(&root)),
            Err(PlatformError::SnapshotTooLarge)
        ));
    }

    #[test]
    fn does_not_follow_directory_junctions() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("Contoso");
        let target = dir.path().join("Outside");
        fs::create_dir_all(&root).expect("fixture dir");
        fs::create_dir_all(&target).expect("target dir");
        fs::write(target.join("secret.txt"), b"outside").expect("fixture");
        let link = root.join("linked");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run mklink");
        if !status.success() {
            return;
        }

        let snapshot = WindowsSnapshotSource::new()
            .capture(&path_plan(&root))
            .expect("snapshot");

        let link_entry = snapshot
            .files
            .values()
            .find(|entry| entry.path.ends_with("linked"))
            .expect("junction entry");
        assert!(link_entry.reparse_point);
        assert!(snapshot.files.values().all(|entry| {
            entry
                .path
                .file_name()
                .is_none_or(|name| name != "secret.txt")
        }));
    }

    #[test]
    #[ignore = "reads the real Windows registry; run only with UNIS_DISPOSABLE_MACHINE=1"]
    fn captures_real_registry_key() {
        let key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        );
        let plan = SnapshotPlan {
            paths: Vec::new(),
            registry: vec![RegistrySnapshotRoot {
                key: key.clone(),
                source: LeftoverSource::UninstallRegistryKey,
                ownership: OwnershipEvidence::RegisteredUninstallEntry,
            }],
            registry_values: Vec::new(),
        };
        let snapshot = WindowsSnapshotSource::new()
            .capture(&plan)
            .expect("real registry snapshot");
        assert!(snapshot.registry.values().any(|entry| {
            matches!(
                entry,
                RegistrySnapshotEntry::Key { path, .. }
                    if key.normalized_path().as_deref()
                        == unis_core::normalize_registry_path(path).as_deref()
            )
        }));
    }
}
