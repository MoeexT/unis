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

/// Which part of a snapshot plan is currently being read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotPhase {
    Filesystem,
    Registry,
}

/// Progress reported while capturing a bounded snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotProgress {
    pub phase: SnapshotPhase,
    pub completed_roots: usize,
    pub total_roots: usize,
    pub file_entries: usize,
    pub registry_entries: usize,
    pub current_location: Option<String>,
}

/// Observer polled and notified while a snapshot is captured.
pub trait SnapshotObserver {
    fn progress(&mut self, _progress: SnapshotProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by callers that do not need progress or cancellation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopSnapshotObserver;

impl SnapshotObserver for NoopSnapshotObserver {}

/// Captures the locations selected by a snapshot plan.
pub trait SnapshotSource {
    fn capture(&self, plan: &SnapshotPlan) -> Result<UninstallSnapshot, PlatformError>;

    fn capture_observed(
        &self,
        plan: &SnapshotPlan,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<UninstallSnapshot, PlatformError> {
        let _ = observer;
        self.capture(plan)
    }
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
        self.capture_observed(plan, &mut NoopSnapshotObserver)
    }

    fn capture_observed(
        &self,
        plan: &SnapshotPlan,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<UninstallSnapshot, PlatformError> {
        system::capture(plan, self.limits, observer)
    }
}

#[cfg(windows)]
mod system {
    use std::fs;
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

    use super::{SnapshotLimits, SnapshotObserver, SnapshotPhase, SnapshotProgress};
    use crate::PlatformError;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const KEY_NAME_CHARS: usize = 256;
    const MAX_VALUE_NAME_CHARS: usize = 32_768;
    const ROOT_PROGRESS_INTERVAL: usize = 64;
    const PER_ROOT_SUMMARY_ENTRIES: usize = 10_000;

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
        completed_roots: usize,
        total_roots: usize,
        phase: SnapshotPhase,
        current_location: Option<String>,
        last_reported_entries: usize,
    }

    fn check_cancel(observer: &dyn SnapshotObserver) -> Result<(), PlatformError> {
        if observer.should_cancel() {
            Err(PlatformError::ScanCancelled)
        } else {
            Ok(())
        }
    }

    fn emit_progress(observer: &mut dyn SnapshotObserver, state: &mut CaptureState) {
        let entries = state.file_entries + state.registry_entries;
        observer.progress(SnapshotProgress {
            phase: state.phase,
            completed_roots: state.completed_roots,
            total_roots: state.total_roots,
            file_entries: state.file_entries,
            registry_entries: state.registry_entries,
            current_location: state.current_location.clone(),
        });
        state.last_reported_entries = entries;
    }

    fn maybe_emit_entry_progress(observer: &mut dyn SnapshotObserver, state: &mut CaptureState) {
        let entries = state.file_entries + state.registry_entries;
        if entries.saturating_sub(state.last_reported_entries) >= 128 {
            emit_progress(observer, state);
        }
    }

    pub fn capture(
        plan: &SnapshotPlan,
        limits: SnapshotLimits,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<UninstallSnapshot, PlatformError> {
        check_cancel(observer)?;
        let total_roots = plan.paths.len() + plan.registry.len() + plan.registry_values.len();
        let mut snapshot = UninstallSnapshot::default();
        let mut state = CaptureState {
            limits,
            file_entries: 0,
            registry_entries: 0,
            completed_roots: 0,
            total_roots,
            phase: SnapshotPhase::Filesystem,
            current_location: None,
            last_reported_entries: 0,
        };

        for root in &plan.paths {
            check_cancel(observer)?;
            let normalized = NormalizedPath::parse(&root.path)
                .map_err(|_| PlatformError::SnapshotInvalidRoot)?;
            if normalized.is_filesystem_root() {
                return Err(PlatformError::SnapshotInvalidRoot);
            }
            let phase_changed = state.phase != SnapshotPhase::Filesystem;
            state.phase = SnapshotPhase::Filesystem;
            state.current_location = Some(root.path.to_string_lossy().into_owned());
            if state.completed_roots == 0
                || phase_changed
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                emit_progress(observer, &mut state);
            }
            if plan.capture_file_descendants {
                capture_path(&root.path, 0, &mut snapshot, &mut state, observer)?;
            } else {
                capture_path_summary(&root.path, &mut snapshot, &mut state, observer)?;
            }
            state.completed_roots += 1;
            if state.completed_roots == state.total_roots
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                emit_progress(observer, &mut state);
            }
        }
        for root in &plan.registry {
            check_cancel(observer)?;
            let normalized = root
                .key
                .normalized_path()
                .ok_or(PlatformError::SnapshotInvalidRoot)?;
            let phase_changed = state.phase != SnapshotPhase::Registry;
            state.phase = SnapshotPhase::Registry;
            state.current_location = Some(normalized.clone());
            if state.completed_roots == 0
                || phase_changed
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                emit_progress(observer, &mut state);
            }
            if !plan.capture_registry_descendants
                && state.registry_entries >= state.limits.max_registry_entries
            {
                state.completed_roots += 1;
                continue;
            }
            capture_registry_root(
                &root.key,
                &normalized,
                plan.capture_registry_descendants,
                &mut snapshot,
                &mut state,
                observer,
            )?;
            state.completed_roots += 1;
            if state.completed_roots == state.total_roots
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                emit_progress(observer, &mut state);
            }
        }
        for root in &plan.registry_values {
            check_cancel(observer)?;
            let phase_changed = state.phase != SnapshotPhase::Registry;
            state.phase = SnapshotPhase::Registry;
            if state.completed_roots == 0
                || phase_changed
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                state.current_location = root.key.normalized_path();
                emit_progress(observer, &mut state);
            }
            if !plan.capture_registry_descendants {
                let normalized = root
                    .key
                    .normalized_path()
                    .ok_or(PlatformError::SnapshotInvalidRoot)?;
                capture_registry_value(
                    &root.key,
                    &root.name,
                    &normalized,
                    &mut snapshot,
                    &mut state,
                    observer,
                )?;
                state.completed_roots += 1;
                if state.completed_roots == state.total_roots
                    || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
                {
                    state.current_location = Some(normalized);
                    emit_progress(observer, &mut state);
                }
                continue;
            }
            let key_entry =
                RegistrySnapshotEntry::key(root.key.hive, root.key.view, root.key.path.clone());
            let key_id = key_entry.id().ok_or(PlatformError::SnapshotInvalidRoot)?;
            if snapshot.registry.contains_key(&key_id) {
                state.completed_roots += 1;
                if state.completed_roots == state.total_roots
                    || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
                {
                    emit_progress(observer, &mut state);
                }
                continue;
            }
            let normalized = root
                .key
                .normalized_path()
                .ok_or(PlatformError::SnapshotInvalidRoot)?;
            state.current_location = Some(normalized.clone());
            capture_registry_root(
                &root.key,
                &normalized,
                true,
                &mut snapshot,
                &mut state,
                observer,
            )?;
            state.completed_roots += 1;
            if state.completed_roots == state.total_roots
                || state.completed_roots.is_multiple_of(ROOT_PROGRESS_INTERVAL)
            {
                emit_progress(observer, &mut state);
            }
        }
        check_cancel(observer)?;
        Ok(snapshot)
    }

    fn capture_path(
        path: &Path,
        depth: usize,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<bool, PlatformError> {
        check_cancel(observer)?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => return Ok(false),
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
        maybe_emit_entry_progress(observer, state);

        if kind == FilesystemKind::Directory && !reparse_point {
            let entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(_) => return Ok(true),
            };
            let mut children = Vec::new();
            for entry in entries {
                check_cancel(observer)?;
                let Ok(entry) = entry else {
                    continue;
                };
                children.push(entry.path());
            }
            children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
            if !children.is_empty() && depth >= state.limits.max_file_depth {
                return Err(PlatformError::SnapshotTooLarge);
            }
            for child in children {
                check_cancel(observer)?;
                capture_path(&child, depth + 1, snapshot, state, observer)?;
            }
        }
        Ok(true)
    }

    /// Capture one filesystem root in summary mode for standalone / global scans.
    ///
    /// Records the root entry with its bounded accumulated size and at most one
    /// nested reparse-point marker so `contains_reparse_point` protection still
    /// holds without storing every descendant or failing the entire scan when
    /// one orphan directory is unusually large or deeply nested.
    fn capture_path_summary(
        path: &Path,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<bool, PlatformError> {
        check_cancel(observer)?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => return Ok(false),
        };
        let normalized =
            NormalizedPath::parse(path).map_err(|_| PlatformError::SnapshotInvalidData)?;
        let kind = if metadata.is_dir() {
            FilesystemKind::Directory
        } else {
            FilesystemKind::File
        };
        let reparse_point = is_reparse_point(&metadata);
        let modified = metadata.modified().ok().and_then(snapshot_timestamp);
        let mut total_size = if kind == FilesystemKind::File {
            metadata.len()
        } else {
            0
        };
        state.file_entries += 1;
        maybe_emit_entry_progress(observer, state);

        let mut nested_reparse: Option<FilesystemSnapshotEntry> = None;
        if kind == FilesystemKind::Directory && !reparse_point {
            let entry_budget = state.limits.max_file_entries.min(PER_ROOT_SUMMARY_ENTRIES);
            let mut inspected = 1usize;
            let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(path.to_path_buf(), 0)];
            while let Some((dir, depth)) = stack.pop() {
                check_cancel(observer)?;
                if inspected >= entry_budget || depth >= state.limits.max_file_depth {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries {
                    check_cancel(observer)?;
                    if inspected >= entry_budget {
                        break;
                    }
                    let Ok(entry) = entry else {
                        continue;
                    };
                    let child_path = entry.path();
                    let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
                        continue;
                    };
                    inspected += 1;
                    state.file_entries += 1;
                    maybe_emit_entry_progress(observer, state);

                    let child_reparse = is_reparse_point(&child_meta);
                    let child_dir = child_meta.is_dir();
                    if child_reparse {
                        if nested_reparse.is_none()
                            && let Ok(child_norm) = NormalizedPath::parse(&child_path)
                        {
                            nested_reparse = Some(FilesystemSnapshotEntry {
                                path: child_path,
                                normalized_path: child_norm,
                                kind: if child_dir {
                                    FilesystemKind::Directory
                                } else {
                                    FilesystemKind::File
                                },
                                size: 0,
                                modified: child_meta.modified().ok().and_then(snapshot_timestamp),
                                reparse_point: true,
                            });
                        }
                        continue;
                    }
                    if child_dir {
                        if depth + 1 < state.limits.max_file_depth {
                            stack.push((child_path, depth + 1));
                        }
                    } else {
                        total_size = total_size.saturating_add(child_meta.len());
                    }
                }
            }
        }

        snapshot.files.insert(
            normalized.clone(),
            FilesystemSnapshotEntry {
                path: path.to_path_buf(),
                normalized_path: normalized,
                kind,
                size: total_size,
                modified,
                reparse_point,
            },
        );
        if let Some(marker) = nested_reparse {
            snapshot
                .files
                .insert(marker.normalized_path.clone(), marker);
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
        capture_descendants: bool,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<(), PlatformError> {
        check_cancel(observer)?;
        let Some(owned) = open_registry_key(key, normalized)? else {
            return Ok(());
        };
        if capture_descendants {
            capture_registry_key(
                &owned, key.hive, key.view, &key.path, 0, snapshot, state, observer,
            )
        } else {
            record_registry_key(key.hive, key.view, &key.path, snapshot, state, observer)
        }
    }

    fn open_registry_key(
        key: &RegistryKeyRef,
        normalized: &str,
    ) -> Result<Option<OwnedKey>, PlatformError> {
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
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(registry_error(normalized, code));
        }
        Ok(Some(OwnedKey(handle)))
    }

    fn capture_registry_value(
        key: &RegistryKeyRef,
        name: &str,
        normalized: &str,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<(), PlatformError> {
        check_cancel(observer)?;
        let Some(owned) = open_registry_key(key, normalized)? else {
            return Ok(());
        };
        let Some((value_type, data)) =
            read_value_optional(&owned, name, normalized, &state.limits)?
        else {
            return Ok(());
        };
        if state.registry_entries >= state.limits.max_registry_entries {
            return Err(PlatformError::SnapshotTooLarge);
        }
        let entry = RegistrySnapshotEntry::value(
            key.hive,
            key.view,
            key.path.clone(),
            name,
            value_type,
            data,
        );
        let id = entry.id().ok_or(PlatformError::SnapshotInvalidData)?;
        state.registry_entries += 1;
        snapshot.registry.insert(id, entry);
        maybe_emit_entry_progress(observer, state);
        Ok(())
    }

    fn capture_registry_key(
        key: &OwnedKey,
        hive: RegistryHive,
        view: RegistryView,
        path: &str,
        depth: usize,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<(), PlatformError> {
        check_cancel(observer)?;
        let normalized = normalize_registry_path(path).ok_or(PlatformError::SnapshotInvalidData)?;
        record_registry_key(hive, view, path, snapshot, state, observer)?;

        for name in enumerate_value_names(key, &normalized, observer)? {
            check_cancel(observer)?;
            let Some((value_type, data)) =
                read_value_optional(key, &name, &normalized, &state.limits)?
            else {
                continue;
            };
            let entry =
                RegistrySnapshotEntry::value(hive, view, path.to_string(), name, value_type, data);
            let id = entry.id().ok_or(PlatformError::SnapshotInvalidData)?;
            if state.registry_entries >= state.limits.max_registry_entries {
                return Err(PlatformError::SnapshotTooLarge);
            }
            state.registry_entries += 1;
            snapshot.registry.insert(id, entry);
            maybe_emit_entry_progress(observer, state);
        }

        let subkeys = enumerate_subkey_names(key, &normalized, observer)?;
        if !subkeys.is_empty() && depth >= state.limits.max_registry_depth {
            return Err(PlatformError::SnapshotTooLarge);
        }
        for name in subkeys {
            check_cancel(observer)?;
            if name.contains(['\\', '/', '\0']) {
                return Err(PlatformError::SnapshotInvalidData);
            }
            let child = open_subkey(key, &name, &normalized)?;
            let child_path = format!(r"{path}\{name}");
            capture_registry_key(
                &child,
                hive,
                view,
                &child_path,
                depth + 1,
                snapshot,
                state,
                observer,
            )?;
        }
        Ok(())
    }

    fn record_registry_key(
        hive: RegistryHive,
        view: RegistryView,
        path: &str,
        snapshot: &mut UninstallSnapshot,
        state: &mut CaptureState,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<(), PlatformError> {
        if state.registry_entries >= state.limits.max_registry_entries {
            return Err(PlatformError::SnapshotTooLarge);
        }
        let key_entry = RegistrySnapshotEntry::key(hive, view, path.to_string());
        let key_id = key_entry.id().ok_or(PlatformError::SnapshotInvalidData)?;
        state.registry_entries += 1;
        snapshot.registry.insert(key_id, key_entry);
        maybe_emit_entry_progress(observer, state);
        Ok(())
    }

    fn enumerate_value_names(
        key: &OwnedKey,
        key_label: &str,
        observer: &mut dyn SnapshotObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = vec![0u16; 16_384];
        let mut index = 0u32;
        loop {
            check_cancel(observer)?;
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
        observer: &mut dyn SnapshotObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_CHARS];
        let mut index = 0u32;
        loop {
            check_cancel(observer)?;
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

    fn read_value_optional(
        key: &OwnedKey,
        name: &str,
        key_label: &str,
        limits: &SnapshotLimits,
    ) -> Result<Option<(u32, Vec<u8>)>, PlatformError> {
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
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(registry_error(key_label, code));
        }
        let byte_length = size as usize;
        if byte_length > limits.max_registry_value_bytes {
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
        Ok(Some((value_type.0, data)))
    }
}

#[cfg(not(windows))]
mod system {
    use unis_core::{SnapshotPlan, UninstallSnapshot};

    use super::{SnapshotLimits, SnapshotObserver};
    use crate::PlatformError;

    pub fn capture(
        _plan: &SnapshotPlan,
        _limits: SnapshotLimits,
        _observer: &mut dyn SnapshotObserver,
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
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_SAM_FLAGS, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteTreeW, RegOpenKeyExW,
        RegSetValueExW,
    };
    use windows::core::PCWSTR;

    use super::{
        SnapshotLimits, SnapshotObserver, SnapshotPhase, SnapshotProgress, SnapshotSource,
        WindowsSnapshotSource,
    };
    use crate::PlatformError;

    const KEY_DELETE: REG_SAM_FLAGS = REG_SAM_FLAGS(0x0001_0000);

    struct RecordingSnapshotObserver {
        events: Vec<SnapshotProgress>,
        cancel_at_entries: Option<usize>,
    }

    impl RecordingSnapshotObserver {
        fn new() -> Self {
            Self {
                events: Vec::new(),
                cancel_at_entries: None,
            }
        }
    }

    impl SnapshotObserver for RecordingSnapshotObserver {
        fn progress(&mut self, progress: SnapshotProgress) {
            self.events.push(progress);
        }

        fn should_cancel(&self) -> bool {
            self.cancel_at_entries.is_some_and(|limit| {
                self.events.last().is_some_and(|progress| {
                    progress.file_entries + progress.registry_entries >= limit
                })
            })
        }
    }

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
            capture_file_descendants: true,
            capture_registry_descendants: true,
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

        let mut summary_plan = path_plan(&root);
        summary_plan.capture_file_descendants = false;
        let summary_snapshot = limited
            .capture(&summary_plan)
            .expect("summary mode must not abort");
        assert!(
            summary_snapshot
                .files
                .contains_key(&unis_core::NormalizedPath::parse(&root).expect("norm")),
            "summary mode retains the root entry even when the per-root walk budget is small"
        );
        let shallow_summary = shallow
            .capture(&summary_plan)
            .expect("summary mode must not abort on deep trees");
        assert!(
            shallow_summary
                .files
                .contains_key(&unis_core::NormalizedPath::parse(&root).expect("norm"))
        );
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
    fn observed_capture_reports_progress_and_completes_all_roots() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("Contoso");
        fs::create_dir_all(root.join("data")).expect("fixture dirs");
        fs::write(root.join("app.exe"), b"binary").expect("fixture exe");
        fs::write(root.join("data").join("config.ini"), b"mode=test").expect("fixture config");
        let mut observer = RecordingSnapshotObserver::new();

        let snapshot = WindowsSnapshotSource::new()
            .capture_observed(&path_plan(&root), &mut observer)
            .expect("observed snapshot");

        assert_eq!(snapshot.files.len(), 4);
        let first = observer.events.first().expect("initial progress");
        assert_eq!(first.phase, SnapshotPhase::Filesystem);
        assert_eq!(first.completed_roots, 0);
        assert_eq!(first.total_roots, 1);
        assert!(
            first
                .current_location
                .as_deref()
                .is_some_and(|location| location.ends_with("Contoso"))
        );
        let last = observer.events.last().expect("final progress");
        assert_eq!(last.completed_roots, 1);
        assert_eq!(last.total_roots, 1);
        assert!(last.file_entries >= 4);
    }

    #[test]
    fn observed_capture_coalesces_root_progress_for_large_plans() {
        let dir = tempdir().expect("temp dir");
        let plan = SnapshotPlan {
            paths: (0..130)
                .map(|index| {
                    PathSnapshotRoot::new(
                        dir.path().join(format!("missing-{index:03}")),
                        LeftoverSource::InstallLocation,
                        OwnershipEvidence::NameMatch,
                    )
                    .expect("valid root")
                })
                .collect(),
            ..SnapshotPlan::default()
        };
        let mut observer = RecordingSnapshotObserver::new();

        let snapshot = WindowsSnapshotSource::new()
            .capture_observed(&plan, &mut observer)
            .expect("observed snapshot");

        assert!(snapshot.files.is_empty());
        assert!(
            observer.events.len() < 20,
            "expected coalesced progress, got {} events",
            observer.events.len()
        );
        let last = observer.events.last().expect("final progress");
        assert_eq!(last.completed_roots, 130);
        assert_eq!(last.total_roots, 130);
    }

    #[test]
    fn observed_capture_returns_cancelled_without_a_partial_snapshot() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("Contoso");
        fs::create_dir_all(&root).expect("fixture dir");
        for index in 0..160 {
            fs::write(root.join(format!("item-{index:03}.txt")), b"x").expect("fixture file");
        }
        let mut observer = RecordingSnapshotObserver {
            events: Vec::new(),
            cancel_at_entries: Some(128),
        };

        let result =
            WindowsSnapshotSource::new().capture_observed(&path_plan(&root), &mut observer);

        assert!(matches!(result, Err(PlatformError::ScanCancelled)));
        assert!(
            observer
                .events
                .iter()
                .any(|event| event.file_entries >= 128)
        );
    }

    #[test]
    #[ignore = "reads the real Windows registry; run only with UNIS_DISPOSABLE_MACHINE=1"]
    fn captures_real_registry_key() {
        fn wide(value: &str) -> Vec<u16> {
            value.encode_utf16().chain(std::iter::once(0)).collect()
        }

        fn create_key(path: &str) -> HKEY {
            let path = wide(path);
            let mut handle = HKEY::default();
            // SAFETY: the path is NUL-terminated and `handle` is a valid out pointer.
            let code = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    None,
                    PCWSTR::null(),
                    windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
                    KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                    None,
                    &raw mut handle,
                    None,
                )
            };
            assert_eq!(code, ERROR_SUCCESS);
            handle
        }

        fn set_sz(handle: HKEY, name: &str, value: &str) {
            let name = wide(name);
            let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes: Vec<u8> = data.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            // SAFETY: the name is NUL-terminated and the bytes outlive the call.
            let code = unsafe {
                RegSetValueExW(handle, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes))
            };
            assert_eq!(code, ERROR_SUCCESS);
        }

        fn delete_under_contoso(root_path: &str) {
            let (parent, leaf) = root_path.rsplit_once('\\').expect("parent path");
            let parent = wide(parent);
            let leaf = wide(leaf);
            let mut handle = HKEY::default();
            // SAFETY: the parent path is NUL-terminated and `handle` is a valid out pointer.
            let code = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(parent.as_ptr()),
                    None,
                    KEY_READ | KEY_WRITE | KEY_DELETE | KEY_WOW64_64KEY,
                    &raw mut handle,
                )
            };
            if code == ERROR_SUCCESS {
                // SAFETY: the parent handle is open for delete and `leaf` is NUL-terminated.
                let _ = unsafe { RegDeleteTreeW(handle, PCWSTR(leaf.as_ptr())) };
                // SAFETY: `leaf` is NUL-terminated and the handle is open in the 64-bit view.
                let _ = unsafe {
                    RegDeleteKeyExW(handle, PCWSTR(leaf.as_ptr()), KEY_WOW64_64KEY.0, None)
                };
                // SAFETY: `handle` came from a successful open and is closed once.
                unsafe {
                    let _ = RegCloseKey(handle);
                }
            }
        }

        let root_path = format!(r"Software\Contoso\unis-snapshot-{}", std::process::id());
        delete_under_contoso(&root_path);
        let target_path = format!(r"{root_path}\target");
        let root = create_key(&root_path);
        let target = create_key(&target_path);
        set_sz(target, "Mode", "test");
        let child = create_key(&format!(r"{target_path}\Settings"));
        // SAFETY: each handle came from a successful create and is closed once.
        unsafe {
            let _ = RegCloseKey(child);
            let _ = RegCloseKey(target);
            let _ = RegCloseKey(root);
        }

        let key = RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            target_path.clone(),
        );
        let plan = SnapshotPlan {
            paths: Vec::new(),
            registry: vec![RegistrySnapshotRoot {
                key: key.clone(),
                source: LeftoverSource::UninstallRegistryKey,
                ownership: OwnershipEvidence::RegisteredUninstallEntry,
            }],
            registry_values: Vec::new(),
            capture_file_descendants: true,
            capture_registry_descendants: true,
        };
        let snapshot = WindowsSnapshotSource::new()
            .capture(&plan)
            .expect("real registry snapshot");
        let has_key = |expected: &str| {
            snapshot.registry.values().any(|entry| {
                matches!(
                    entry,
                    RegistrySnapshotEntry::Key { path, .. }
                        if unis_core::normalize_registry_path(path).as_deref()
                            == unis_core::normalize_registry_path(expected).as_deref()
                )
            })
        };
        assert!(has_key(&target_path));
        assert!(has_key(&format!(r"{target_path}\Settings")));
        assert!(snapshot.registry.values().any(|entry| {
            matches!(
                entry,
                RegistrySnapshotEntry::Value { name, .. } if name == "Mode"
            )
        }));
        delete_under_contoso(&root_path);
    }
}
