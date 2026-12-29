//! Quarantine storage: move files, export registry targets, verify and restore.
//!
//! A backup is built inside a hidden staging directory and published with one
//! directory rename. Only published backups with a valid manifest are listed.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use unis_core::{BackupManifest, BackupSummary, LeftoverTarget, SystemLocations};

use crate::PlatformError;

/// A request to move selected targets into a new quarantine backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRequest {
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    pub targets: Vec<LeftoverTarget>,
}

impl BackupRequest {
    pub fn new(targets: Vec<LeftoverTarget>) -> Self {
        Self {
            app_id: None,
            app_name: None,
            targets,
        }
    }
}

/// Stage reported while a backup is being created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupPhase {
    Capturing,
    Finalizing,
}

/// Progress reported while a backup is being created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupProgress {
    pub phase: BackupPhase,
    pub completed_targets: usize,
    pub total_targets: usize,
}

/// Details about a cancelled backup after rollback was attempted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupCancellation {
    pub phase: BackupPhase,
    pub completed_targets: usize,
    pub total_targets: usize,
    pub rolled_back: bool,
}

/// Outcome of a cancellable backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupRunOutcome {
    Completed {
        manifest: BackupManifest,
        skipped_targets: usize,
    },
    NothingToDo,
    Cancelled(BackupCancellation),
}

/// Progress reported while selected targets are permanently deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectDeleteProgress {
    pub completed_targets: usize,
    pub total_targets: usize,
}

/// Outcome of deleting selected targets without creating a backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectDeleteOutcome {
    Completed {
        deleted_targets: usize,
        skipped_targets: usize,
    },
    NothingToDo,
    Cancelled {
        completed_targets: usize,
        total_targets: usize,
    },
    Failed {
        deleted_targets: usize,
        skipped_targets: usize,
        error: Box<PlatformError>,
    },
}

/// Observer polled and notified while a backup runs off the UI thread.
pub trait BackupObserver {
    fn progress(&mut self, _progress: BackupProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by non-cancellable backup callers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopBackupObserver;

impl BackupObserver for NoopBackupObserver {}

/// Observer polled and notified while targets are permanently deleted.
pub trait DirectDeleteObserver {
    fn progress(&mut self, _progress: DirectDeleteProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by non-cancellable permanent cleanup callers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopDirectDeleteObserver;

impl DirectDeleteObserver for NoopDirectDeleteObserver {}

/// One target checked while preparing a restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlanItem {
    pub target: LeftoverTarget,
    pub exists: bool,
}

/// A verified restore manifest together with current target conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub manifest: BackupManifest,
    pub items: Vec<RestorePlanItem>,
}

impl RestorePlan {
    pub fn has_conflicts(&self) -> bool {
        self.items.iter().any(|item| item.exists)
    }

    pub fn conflict_count(&self) -> usize {
        self.items.iter().filter(|item| item.exists).count()
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &RestorePlanItem> {
        self.items.iter().filter(|item| item.exists)
    }
}

/// Result of a successfully verified restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub backup_id: String,
    pub restored_count: usize,
    pub overwritten_count: usize,
}

/// Limits that keep backup inspection, hashing and registry capture bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_registry_entries: usize,
    pub max_registry_depth: usize,
    pub max_registry_value_bytes: usize,
    pub max_manifest_bytes: usize,
    pub max_metadata_bytes: usize,
}

impl Default for BackupLimits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_depth: 64,
            max_registry_entries: 20_000,
            max_registry_depth: 32,
            max_registry_value_bytes: 1024 * 1024,
            max_manifest_bytes: 16 * 1024 * 1024,
            max_metadata_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Persistent quarantine used by cleanup and restore use cases.
pub trait BackupStore {
    fn root(&self) -> &Path;
    fn backup(&self, request: &BackupRequest) -> Result<BackupRunOutcome, PlatformError>;

    fn backup_with_observer(
        &self,
        request: &BackupRequest,
        observer: &mut dyn BackupObserver,
    ) -> Result<BackupRunOutcome, PlatformError> {
        if observer.should_cancel() {
            return Ok(BackupRunOutcome::Cancelled(BackupCancellation {
                phase: BackupPhase::Capturing,
                completed_targets: 0,
                total_targets: request.targets.len(),
                rolled_back: true,
            }));
        }
        self.backup(request)
    }

    fn list_backups(&self) -> Result<Vec<BackupSummary>, PlatformError>;
    fn load_manifest(&self, backup_id: &str) -> Result<BackupManifest, PlatformError>;
    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, PlatformError>;
    fn restore(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError>;
    /// Restore only the listed targets from a verified backup.
    ///
    /// Every requested target must match a manifest entry exactly.
    fn restore_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        let _ = (backup_id, targets, overwrite_existing);
        Err(PlatformError::Unsupported)
    }
    fn delete_backup(&self, backup_id: &str) -> Result<(), PlatformError>;
}

/// Permanently delete selected leftovers without creating a backup.
pub trait DirectDeleteStore {
    fn delete_targets(
        &self,
        targets: &[LeftoverTarget],
    ) -> Result<DirectDeleteOutcome, PlatformError>;

    fn delete_targets_with_observer(
        &self,
        targets: &[LeftoverTarget],
        observer: &mut dyn DirectDeleteObserver,
    ) -> Result<DirectDeleteOutcome, PlatformError> {
        if observer.should_cancel() {
            return Ok(DirectDeleteOutcome::Cancelled {
                completed_targets: 0,
                total_targets: targets.len(),
            });
        }
        self.delete_targets(targets)
    }
}

/// Return `%LOCALAPPDATA%\unis\backups`, or the sandboxed backup root.
pub fn default_backup_root() -> Option<PathBuf> {
    backup_root_with(
        std::env::var_os("UNIS_SANDBOX_ROOT").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
    )
}

/// Pure directory-resolution helper used by production code and tests.
pub fn backup_root_with(
    sandbox_root: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(root) = sandbox_root.filter(|value| !value.is_empty()) {
        return Some(Path::new(root).join("backups"));
    }
    local_app_data
        .filter(|value| !value.is_empty())
        .map(|base| Path::new(base).join("unis").join("backups"))
}

/// The Windows implementation of the quarantine store.
pub struct WindowsBackupStore {
    root: PathBuf,
    locations: SystemLocations,
    limits: BackupLimits,
    force_copy: bool,
}

impl WindowsBackupStore {
    /// Create a store rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_locations(root, crate::current_system_locations())
    }

    /// Create a store at the standard per-user (or sandboxed) root.
    pub fn default_location() -> Result<Self, PlatformError> {
        default_backup_root()
            .map(Self::new)
            .ok_or(PlatformError::BackupRootUnavailable)
    }

    /// Create a store with explicitly injected system locations.
    pub fn with_locations(root: impl Into<PathBuf>, locations: SystemLocations) -> Self {
        Self {
            root: root.into(),
            locations,
            limits: BackupLimits::default(),
            force_copy: false,
        }
    }

    pub fn with_limits(mut self, limits: BackupLimits) -> Self {
        self.limits = limits;
        self
    }
}

impl BackupStore for WindowsBackupStore {
    fn root(&self) -> &Path {
        &self.root
    }

    fn backup(&self, request: &BackupRequest) -> Result<BackupRunOutcome, PlatformError> {
        #[cfg(windows)]
        {
            system::backup(self, request)
        }
        #[cfg(not(windows))]
        {
            let _ = request;
            Err(PlatformError::Unsupported)
        }
    }

    fn backup_with_observer(
        &self,
        request: &BackupRequest,
        observer: &mut dyn BackupObserver,
    ) -> Result<BackupRunOutcome, PlatformError> {
        #[cfg(windows)]
        {
            system::backup_with_observer(self, request, observer)
        }
        #[cfg(not(windows))]
        {
            let _ = (request, observer);
            Err(PlatformError::Unsupported)
        }
    }

    fn list_backups(&self) -> Result<Vec<BackupSummary>, PlatformError> {
        #[cfg(windows)]
        {
            system::list_backups(self)
        }
        #[cfg(not(windows))]
        {
            Err(PlatformError::Unsupported)
        }
    }

    fn load_manifest(&self, backup_id: &str) -> Result<BackupManifest, PlatformError> {
        #[cfg(windows)]
        {
            system::load_manifest(self, backup_id)
        }
        #[cfg(not(windows))]
        {
            let _ = backup_id;
            Err(PlatformError::Unsupported)
        }
    }

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, PlatformError> {
        #[cfg(windows)]
        {
            system::prepare_restore(self, backup_id)
        }
        #[cfg(not(windows))]
        {
            let _ = backup_id;
            Err(PlatformError::Unsupported)
        }
    }

    fn restore(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        #[cfg(windows)]
        {
            system::restore(self, backup_id, overwrite_existing)
        }
        #[cfg(not(windows))]
        {
            let _ = (backup_id, overwrite_existing);
            Err(PlatformError::Unsupported)
        }
    }

    fn restore_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        #[cfg(windows)]
        {
            system::restore_selected(self, backup_id, targets, overwrite_existing)
        }
        #[cfg(not(windows))]
        {
            let _ = (backup_id, targets, overwrite_existing);
            Err(PlatformError::Unsupported)
        }
    }

    fn delete_backup(&self, backup_id: &str) -> Result<(), PlatformError> {
        #[cfg(windows)]
        {
            system::delete_backup(self, backup_id)
        }
        #[cfg(not(windows))]
        {
            let _ = backup_id;
            Err(PlatformError::Unsupported)
        }
    }
}

impl DirectDeleteStore for WindowsBackupStore {
    fn delete_targets(
        &self,
        targets: &[LeftoverTarget],
    ) -> Result<DirectDeleteOutcome, PlatformError> {
        #[cfg(windows)]
        {
            system::direct_delete(self, targets, &mut NoopDirectDeleteObserver)
        }
        #[cfg(not(windows))]
        {
            let _ = targets;
            Err(PlatformError::Unsupported)
        }
    }

    fn delete_targets_with_observer(
        &self,
        targets: &[LeftoverTarget],
        observer: &mut dyn DirectDeleteObserver,
    ) -> Result<DirectDeleteOutcome, PlatformError> {
        #[cfg(windows)]
        {
            system::direct_delete(self, targets, observer)
        }
        #[cfg(not(windows))]
        {
            let _ = (targets, observer);
            Err(PlatformError::Unsupported)
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::OsStr;
    use std::fs::{self, File, FileTimes, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use unis_core::{
        BACKUP_MANIFEST_FILE, BackupEntry, BackupFileKind, BackupManifest, BackupPayload,
        BackupSummary, LeftoverTarget, RegistryHive, RegistryKeyBackup, RegistryKeyRef,
        RegistryValueBackup, RegistryValueRecord, RegistryView, Sha256, TreeItem,
        directory_tree_digest, hex_encode, is_valid_backup_id, is_valid_stored_path,
        normalize_backup_targets, normalize_registry_path, render_registry_key_export,
        render_registry_value_export, sha256_hex, validate_backup_target, validate_manifest,
    };
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
        ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
        KEY_WOW64_64KEY, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_VALUE_TYPE,
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteTreeW, RegDeleteValueW,
        RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{
        BackupCancellation, BackupLimits, BackupObserver, BackupPhase, BackupProgress,
        BackupRequest, BackupRunOutcome, DirectDeleteObserver, DirectDeleteOutcome,
        DirectDeleteProgress, NoopBackupObserver, RestorePlan, RestorePlanItem, RestoreReport,
        WindowsBackupStore,
    };
    use crate::PlatformError;

    const KEY_DELETE: REG_SAM_FLAGS = REG_SAM_FLAGS(0x0001_0000);
    const KEY_NAME_CHARS: usize = 256;
    const MAX_VALUE_NAME_CHARS: usize = 32_768;
    const IO_COPY_BUFFER: usize = 64 * 1024;
    const ERROR_NOT_SAME_DEVICE: i32 = 17;
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful registry open or create
            // call and is not used after this guard is dropped.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    struct LimitedDirectory {
        items: Vec<TreeItem>,
        size_bytes: u64,
        file_count: u64,
        directory_count: u64,
        modified_unix: Option<u64>,
    }

    struct DirectoryState {
        entries: usize,
        limits: BackupLimits,
    }

    struct RegistryCaptureState {
        entries: usize,
        estimated_bytes: u64,
        limits: BackupLimits,
    }

    struct RegistryFiles {
        export_bytes: Vec<u8>,
        metadata_bytes: Vec<u8>,
        export_sha256: String,
        metadata_sha256: String,
    }

    pub(super) fn backup(
        store: &WindowsBackupStore,
        request: &BackupRequest,
    ) -> Result<BackupRunOutcome, PlatformError> {
        backup_with_observer(store, request, &mut NoopBackupObserver)
    }

    pub(super) fn backup_with_observer(
        store: &WindowsBackupStore,
        request: &BackupRequest,
        observer: &mut dyn BackupObserver,
    ) -> Result<BackupRunOutcome, PlatformError> {
        let root = ensure_root(&store.root)?;
        validate_request(request)?;
        let targets = normalize_backup_targets(&request.targets);
        if targets.is_empty() {
            return Err(PlatformError::BackupInvalidRequest);
        }
        let total_targets = targets.len();
        for target in &targets {
            validate_target(store, target)?;
        }
        if observer.should_cancel() {
            return Ok(BackupRunOutcome::Cancelled(BackupCancellation {
                phase: BackupPhase::Capturing,
                completed_targets: 0,
                total_targets,
                rolled_back: true,
            }));
        }
        observer.progress(BackupProgress {
            phase: BackupPhase::Capturing,
            completed_targets: 0,
            total_targets,
        });

        let (backup_id, staging) = create_staging(&root)?;
        let created_at = unix_now();
        let mut manifest = BackupManifest::new(backup_id.clone(), created_at);
        manifest.app_id = request.app_id.clone();
        manifest.app_name = request.app_name.clone();
        let mut completed = Vec::new();
        let mut skipped_targets = 0usize;

        for (index, target) in targets.iter().enumerate() {
            if observer.should_cancel() {
                return Ok(cancel_backup(
                    &staging,
                    &completed,
                    store,
                    BackupPhase::Capturing,
                    total_targets,
                ));
            }
            let entry = match capture_target(store, &staging, index + 1, target, observer) {
                Ok(Some(entry)) => entry,
                Ok(None) => {
                    skipped_targets += 1;
                    observer.progress(BackupProgress {
                        phase: BackupPhase::Capturing,
                        completed_targets: index + 1,
                        total_targets,
                    });
                    continue;
                }
                Err(PlatformError::BackupCancelled) => {
                    return Ok(cancel_backup(
                        &staging,
                        &completed,
                        store,
                        BackupPhase::Capturing,
                        total_targets,
                    ));
                }
                Err(error) => {
                    let rolled_back = rollback_entries(&staging, &completed, &store.limits);
                    if rolled_back && error != PlatformError::BackupRollbackIncomplete {
                        let _ = remove_path(&staging);
                    }
                    return Err(error);
                }
            };
            completed.push(entry.clone());
            manifest.entries.push(entry);
            observer.progress(BackupProgress {
                phase: BackupPhase::Capturing,
                completed_targets: index + 1,
                total_targets,
            });
        }

        if completed.is_empty() {
            let _ = remove_path(&staging);
            return Ok(BackupRunOutcome::NothingToDo);
        }

        if observer.should_cancel() {
            return Ok(cancel_backup(
                &staging,
                &completed,
                store,
                BackupPhase::Capturing,
                total_targets,
            ));
        }
        observer.progress(BackupProgress {
            phase: BackupPhase::Finalizing,
            completed_targets: total_targets,
            total_targets,
        });
        if observer.should_cancel() {
            return Ok(cancel_backup(
                &staging,
                &completed,
                store,
                BackupPhase::Finalizing,
                total_targets,
            ));
        }

        if let Err(error) = validate_manifest(&manifest) {
            let _ = error;
            let rolled_back = rollback_entries(&staging, &completed, &store.limits);
            if rolled_back {
                let _ = remove_path(&staging);
            }
            return Err(PlatformError::BackupInvalidManifest);
        }
        let bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| PlatformError::BackupInvalidManifest)?;
        if bytes.len() > store.limits.max_manifest_bytes {
            let rolled_back = rollback_entries(&staging, &completed, &store.limits);
            if rolled_back {
                let _ = remove_path(&staging);
            }
            return Err(PlatformError::BackupTooLarge);
        }
        if observer.should_cancel() {
            return Ok(cancel_backup(
                &staging,
                &completed,
                store,
                BackupPhase::Finalizing,
                total_targets,
            ));
        }
        if let Err(error) = write_new_file(&staging.join(BACKUP_MANIFEST_FILE), &bytes) {
            let rolled_back = rollback_entries(&staging, &completed, &store.limits);
            if rolled_back {
                let _ = remove_path(&staging);
            }
            return Err(error);
        }
        if observer.should_cancel() {
            return Ok(cancel_backup(
                &staging,
                &completed,
                store,
                BackupPhase::Finalizing,
                total_targets,
            ));
        }

        let final_path = root.join(&backup_id);
        if fs::rename(&staging, &final_path).is_err() {
            let rolled_back = rollback_entries(&staging, &completed, &store.limits);
            if rolled_back {
                let _ = remove_path(&staging);
            }
            return Err(PlatformError::BackupIo);
        }
        Ok(BackupRunOutcome::Completed {
            manifest,
            skipped_targets,
        })
    }

    pub(super) fn direct_delete(
        store: &WindowsBackupStore,
        requested: &[LeftoverTarget],
        observer: &mut dyn DirectDeleteObserver,
    ) -> Result<DirectDeleteOutcome, PlatformError> {
        let targets = normalize_backup_targets(requested);
        if targets.is_empty() {
            return Err(PlatformError::BackupInvalidRequest);
        }
        let total_targets = targets.len();
        for target in &targets {
            validate_target(store, target)?;
        }
        if observer.should_cancel() {
            return Ok(DirectDeleteOutcome::Cancelled {
                completed_targets: 0,
                total_targets,
            });
        }

        let mut any_present = false;
        for target in &targets {
            if observer.should_cancel() {
                return Ok(DirectDeleteOutcome::Cancelled {
                    completed_targets: 0,
                    total_targets,
                });
            }
            if !target_exists(target)? {
                continue;
            }
            any_present = true;
            if let LeftoverTarget::FileSystem(path) = target {
                let cancel = DirectDeleteBackupObserver {
                    observer: &mut *observer,
                };
                match ensure_tree_removable_with_fallback(
                    path,
                    Some(&cancel),
                    &PlatformError::CleanupIo,
                ) {
                    Ok(()) => {}
                    Err(PlatformError::BackupCancelled) => {
                        return Ok(DirectDeleteOutcome::Cancelled {
                            completed_targets: 0,
                            total_targets,
                        });
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if !any_present {
            return Ok(DirectDeleteOutcome::NothingToDo);
        }

        observer.progress(DirectDeleteProgress {
            completed_targets: 0,
            total_targets,
        });
        let mut deleted_targets = 0usize;
        let mut skipped_targets = 0usize;
        for target in &targets {
            if observer.should_cancel() {
                return Ok(DirectDeleteOutcome::Cancelled {
                    completed_targets: deleted_targets,
                    total_targets,
                });
            }
            match delete_direct_target(target) {
                Ok(true) => deleted_targets += 1,
                Ok(false) => skipped_targets += 1,
                Err(PlatformError::AccessDenied) if deleted_targets == 0 => {
                    return Err(PlatformError::AccessDenied);
                }
                Err(error) => {
                    return Ok(DirectDeleteOutcome::Failed {
                        deleted_targets,
                        skipped_targets,
                        error: Box::new(error),
                    });
                }
            }
            observer.progress(DirectDeleteProgress {
                completed_targets: deleted_targets,
                total_targets,
            });
        }
        if deleted_targets == 0 {
            Ok(DirectDeleteOutcome::NothingToDo)
        } else {
            Ok(DirectDeleteOutcome::Completed {
                deleted_targets,
                skipped_targets,
            })
        }
    }

    struct DirectDeleteBackupObserver<'a> {
        observer: &'a mut dyn DirectDeleteObserver,
    }

    impl BackupObserver for DirectDeleteBackupObserver<'_> {
        fn should_cancel(&self) -> bool {
            self.observer.should_cancel()
        }
    }

    fn delete_direct_target(target: &LeftoverTarget) -> Result<bool, PlatformError> {
        match target {
            LeftoverTarget::FileSystem(path) => {
                match fs::symlink_metadata(path) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                    Err(error) => {
                        return Err(io_error_to_platform(&error, &PlatformError::CleanupIo));
                    }
                }
                remove_path_with_fallback(path, &PlatformError::CleanupIo)?;
                match fs::symlink_metadata(path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
                    _ => Err(PlatformError::CleanupIo),
                }
            }
            LeftoverTarget::RegistryKey(key) => {
                if !registry_key_exists(key)? {
                    return Ok(false);
                }
                delete_registry_key(key)?;
                if registry_key_exists(key)? {
                    Err(PlatformError::AccessDenied)
                } else {
                    Ok(true)
                }
            }
            LeftoverTarget::RegistryValue { key, name } => {
                if !registry_value_exists(key, name)? {
                    return Ok(false);
                }
                delete_registry_value(key, name)?;
                if registry_value_exists(key, name)? {
                    Err(PlatformError::AccessDenied)
                } else {
                    Ok(true)
                }
            }
        }
    }

    fn cancel_backup(
        staging: &Path,
        completed: &[BackupEntry],
        store: &WindowsBackupStore,
        phase: BackupPhase,
        total_targets: usize,
    ) -> BackupRunOutcome {
        let rolled_back = rollback_entries(staging, completed, &store.limits);
        if rolled_back {
            let _ = remove_path(staging);
        }
        BackupRunOutcome::Cancelled(BackupCancellation {
            phase,
            completed_targets: completed.len(),
            total_targets,
            rolled_back,
        })
    }

    fn check_cancelled(cancel: Option<&dyn BackupObserver>) -> Result<(), PlatformError> {
        if cancel.is_some_and(|observer| observer.should_cancel()) {
            Err(PlatformError::BackupCancelled)
        } else {
            Ok(())
        }
    }

    fn validate_request(request: &BackupRequest) -> Result<(), PlatformError> {
        for (label, limit) in [
            (request.app_id.as_deref(), 2048usize),
            (request.app_name.as_deref(), 1024usize),
        ] {
            if label.is_some_and(|value| value.len() > limit || value.contains('\0')) {
                return Err(PlatformError::BackupInvalidRequest);
            }
        }
        Ok(())
    }

    fn ensure_root(root: &Path) -> Result<PathBuf, PlatformError> {
        let normalized = unis_core::NormalizedPath::parse(root)
            .map_err(|_| PlatformError::BackupRootUnavailable)?;
        if normalized.is_filesystem_root() {
            return Err(PlatformError::BackupRootUnavailable);
        }
        fs::create_dir_all(root).map_err(|_| PlatformError::BackupRootUnavailable)?;
        let metadata =
            fs::symlink_metadata(root).map_err(|_| PlatformError::BackupRootUnavailable)?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupRootUnavailable);
        }
        ensure_no_reparse_ancestors(root, false)?;
        Ok(root.to_path_buf())
    }

    fn validate_target(
        store: &WindowsBackupStore,
        target: &LeftoverTarget,
    ) -> Result<(), PlatformError> {
        validate_backup_target(target, &store.locations)
            .map_err(|_| PlatformError::BackupUnsafeTarget)?;
        if let LeftoverTarget::FileSystem(path) = target {
            let normalized = unis_core::NormalizedPath::parse(path)
                .map_err(|_| PlatformError::BackupUnsafeTarget)?;
            let root = unis_core::NormalizedPath::parse(&store.root)
                .map_err(|_| PlatformError::BackupRootUnavailable)?;
            if normalized.is_same_or_ancestor_of(&root) || root.is_same_or_ancestor_of(&normalized)
            {
                return Err(PlatformError::BackupUnsafeTarget);
            }
            ensure_no_reparse_ancestors(path, true)?;
        }
        Ok(())
    }

    fn create_staging(root: &Path) -> Result<(String, PathBuf), PlatformError> {
        for _ in 0..32 {
            let now = unix_now();
            let token = random_token()?;
            let id = format!("{now}-{token}");
            if !is_valid_backup_id(&id) {
                continue;
            }
            let final_path = root.join(&id);
            if final_path.exists() {
                continue;
            }
            let staging = root.join(format!(".staging-{id}"));
            match fs::create_dir(&staging) {
                Ok(()) => return Ok((id, staging)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(PlatformError::BackupIo),
            }
        }
        Err(PlatformError::BackupRootUnavailable)
    }

    fn random_token() -> Result<String, PlatformError> {
        use windows::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };

        let mut bytes = [0u8; 4];
        // SAFETY: the output buffer is writable and the system-preferred RNG
        // does not require an algorithm handle.
        let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status.0 < 0 {
            return Err(PlatformError::BackupIo);
        }
        Ok(hex_encode(&bytes))
    }

    fn capture_target(
        store: &WindowsBackupStore,
        staging: &Path,
        ordinal: usize,
        target: &LeftoverTarget,
        observer: &dyn BackupObserver,
    ) -> Result<Option<BackupEntry>, PlatformError> {
        match target {
            LeftoverTarget::FileSystem(path) => {
                capture_filesystem(store, staging, ordinal, target, path, Some(observer))
            }
            LeftoverTarget::RegistryKey(key) => {
                capture_registry_key(staging, ordinal, target, key, &store.limits, Some(observer))
            }
            LeftoverTarget::RegistryValue { key, name } => capture_registry_value(
                staging,
                ordinal,
                target,
                key,
                name,
                &store.limits,
                Some(observer),
            ),
        }
    }

    fn capture_filesystem(
        store: &WindowsBackupStore,
        staging: &Path,
        ordinal: usize,
        target: &LeftoverTarget,
        path: &Path,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<Option<BackupEntry>, PlatformError> {
        check_cancelled(cancel)?;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(PlatformError::BackupIo),
        };
        if is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        let stored_path = format!("files/{ordinal:04}");
        let destination = staging.join(&stored_path);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|_| PlatformError::BackupIo)?;
        }
        let captured_at = unix_now();
        let payload;
        let verify = if metadata.is_dir() {
            let inspection = inspect_directory(path, &store.limits, cancel)?;
            payload = BackupPayload::Directory {
                stored_path: stored_path.clone(),
                size_bytes: inspection.size_bytes,
                sha256: directory_tree_digest(&inspection.items),
                file_count: inspection.file_count,
                directory_count: inspection.directory_count,
                modified_unix: inspection.modified_unix,
            };
            DirectoryExpectation {
                sha256: match &payload {
                    BackupPayload::Directory { sha256, .. } => sha256.clone(),
                    _ => unreachable!(),
                },
                size_bytes: inspection.size_bytes,
                file_count: inspection.file_count,
                directory_count: inspection.directory_count,
            }
        } else if metadata.is_file() {
            let (size_bytes, sha256) = hash_file(path, cancel)?;
            payload = BackupPayload::File {
                stored_path: stored_path.clone(),
                size_bytes,
                sha256: sha256.clone(),
                modified_unix: modified_unix(&metadata),
            };
            DirectoryExpectation {
                sha256,
                size_bytes,
                file_count: 1,
                directory_count: 0,
            }
        } else {
            return Err(PlatformError::BackupUnsafeTarget);
        };

        if !store.force_copy {
            check_cancelled(cancel)?;
            match fs::rename(path, &destination) {
                Ok(()) => {
                    let verified = if metadata.is_dir() {
                        verify_directory(&destination, &verify, &store.limits, None)
                    } else {
                        verify_file(&destination, verify.size_bytes, &verify.sha256, None)
                    };
                    if verified.is_err() {
                        return match fs::rename(&destination, path) {
                            Ok(()) => Err(PlatformError::BackupIo),
                            Err(_) => Err(PlatformError::BackupRollbackIncomplete),
                        };
                    }
                    return Ok(Some(BackupEntry {
                        target: target.clone(),
                        captured_at,
                        payload,
                    }));
                }
                Err(error) if error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {}
                Err(error) => return Err(io_error_to_platform(&error, &PlatformError::BackupIo)),
            }
        }

        let copy_result = if metadata.is_dir() {
            copy_directory_tree(path, &destination, &store.limits, cancel)
        } else {
            copy_file_with_metadata(path, &destination, cancel)
        };
        if let Err(error) = copy_result {
            return Err(discard_failed_copy(&destination, error));
        }
        let verified = if metadata.is_dir() {
            verify_directory(&destination, &verify, &store.limits, cancel)
        } else {
            verify_file(&destination, verify.size_bytes, &verify.sha256, cancel)
        };
        if let Err(error) = verified {
            return Err(discard_failed_copy(&destination, error));
        }

        let preflight = if metadata.is_dir() {
            ensure_tree_removable(path, cancel)
        } else {
            Ok(())
        };
        if let Err(error) = preflight {
            return Err(discard_failed_copy(&destination, error));
        }
        if check_cancelled(cancel).is_err() {
            return Err(discard_failed_copy(
                &destination,
                PlatformError::BackupCancelled,
            ));
        }

        let removal = if metadata.is_dir() {
            remove_path(path)
        } else {
            remove_file_force(path)
        };
        if removal.is_err() {
            let restored = if metadata.is_dir() {
                restore_path_overlay(&destination, path, &store.limits).is_ok()
                    && verify_directory(path, &verify, &store.limits, None).is_ok()
            } else {
                path.exists()
            };
            if restored {
                let _ = remove_path(&destination);
                return Err(PlatformError::BackupIo);
            }
            // The complete verified copy is kept if source cleanup failed
            // partially, so publishing the entry is safer than discarding it.
        }
        Ok(Some(BackupEntry {
            target: target.clone(),
            captured_at,
            payload,
        }))
    }

    fn discard_failed_copy(destination: &Path, error: PlatformError) -> PlatformError {
        if remove_path(destination).is_ok() {
            error
        } else {
            PlatformError::BackupRollbackIncomplete
        }
    }

    struct DirectoryExpectation {
        sha256: String,
        size_bytes: u64,
        file_count: u64,
        directory_count: u64,
    }

    fn capture_registry_key(
        staging: &Path,
        ordinal: usize,
        target: &LeftoverTarget,
        key: &RegistryKeyRef,
        limits: &BackupLimits,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<Option<BackupEntry>, PlatformError> {
        check_cancelled(cancel)?;
        let normalized = key
            .normalized_path()
            .ok_or(PlatformError::BackupUnsafeTarget)?;
        let mut state = RegistryCaptureState {
            entries: 0,
            estimated_bytes: 0,
            limits: *limits,
        };
        let Some(backup) = read_registry_key_tree(key, &normalized, 0, &mut state, cancel)? else {
            return Ok(None);
        };
        let export_text = render_registry_key_export(&backup);
        let export_bytes = encode_reg_export(&export_text);
        let metadata_bytes =
            serde_json::to_vec_pretty(&backup).map_err(|_| PlatformError::BackupInvalidManifest)?;
        if export_bytes.len().saturating_add(metadata_bytes.len()) > limits.max_metadata_bytes {
            return Err(PlatformError::BackupTooLarge);
        }
        let files = RegistryFiles {
            export_sha256: sha256_hex(&export_bytes),
            metadata_sha256: sha256_hex(&metadata_bytes),
            export_bytes,
            metadata_bytes,
        };
        let export_path = format!("registry/{ordinal:04}.reg");
        let metadata_path = format!("registry/{ordinal:04}.json");
        write_registry_files(staging, &export_path, &metadata_path, &files, cancel)?;
        check_cancelled(cancel)?;
        if let Err(error) = delete_registry_key(key) {
            let _ = merge_registry_key_backup(&backup, limits);
            return Err(error);
        }
        if registry_key_exists(key)? {
            let _ = merge_registry_key_backup(&backup, limits);
            return Err(PlatformError::BackupRegistry { code: 5 });
        }
        Ok(Some(BackupEntry {
            target: target.clone(),
            captured_at: unix_now(),
            payload: BackupPayload::RegistryKey {
                export_path,
                metadata_path,
                export_sha256: files.export_sha256,
                metadata_sha256: files.metadata_sha256,
                size_bytes: files.export_bytes.len() as u64 + files.metadata_bytes.len() as u64,
                value_count: backup.value_count(),
                subkey_count: backup.subkey_count(),
            },
        }))
    }

    fn capture_registry_value(
        staging: &Path,
        ordinal: usize,
        target: &LeftoverTarget,
        key: &RegistryKeyRef,
        value_name: &str,
        limits: &BackupLimits,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<Option<BackupEntry>, PlatformError> {
        check_cancelled(cancel)?;
        let normalized = key
            .normalized_path()
            .ok_or(PlatformError::BackupUnsafeTarget)?;
        let Some(owned) = open_registry_key_for(key, KEY_READ)? else {
            return Ok(None);
        };
        let Some(record) = read_named_value(&owned, value_name, &normalized, limits)? else {
            return Ok(None);
        };
        let backup = RegistryValueBackup {
            hive: key.hive,
            view: key.view,
            path: key.path.clone(),
            value: RegistryValueRecord {
                name: value_name.to_string(),
                value_type: record.0,
                data: record.1,
            },
        };
        let export_text = render_registry_value_export(&backup);
        let export_bytes = encode_reg_export(&export_text);
        let metadata_bytes =
            serde_json::to_vec_pretty(&backup).map_err(|_| PlatformError::BackupInvalidManifest)?;
        let files = RegistryFiles {
            export_sha256: sha256_hex(&export_bytes),
            metadata_sha256: sha256_hex(&metadata_bytes),
            export_bytes,
            metadata_bytes,
        };
        let export_path = format!("registry/{ordinal:04}.reg");
        let metadata_path = format!("registry/{ordinal:04}.json");
        write_registry_files(staging, &export_path, &metadata_path, &files, cancel)?;
        check_cancelled(cancel)?;
        if let Err(error) = delete_registry_value(key, value_name) {
            let _ = set_registry_value(key, &backup.value);
            return Err(error);
        }
        if registry_value_exists(key, value_name)? {
            let _ = set_registry_value(key, &backup.value);
            return Err(PlatformError::BackupRegistry { code: 5 });
        }
        Ok(Some(BackupEntry {
            target: target.clone(),
            captured_at: unix_now(),
            payload: BackupPayload::RegistryValue {
                export_path,
                metadata_path,
                export_sha256: files.export_sha256,
                metadata_sha256: files.metadata_sha256,
                size_bytes: files.export_bytes.len() as u64 + files.metadata_bytes.len() as u64,
            },
        }))
    }

    fn write_registry_files(
        staging: &Path,
        export_path: &str,
        metadata_path: &str,
        files: &RegistryFiles,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        let export_file = staging.join(export_path);
        let metadata_file = staging.join(metadata_path);
        if let Some(parent) = export_file.parent() {
            fs::create_dir_all(parent).map_err(|_| PlatformError::BackupIo)?;
        }
        write_new_file(&export_file, &files.export_bytes)?;
        write_new_file(&metadata_file, &files.metadata_bytes)?;
        verify_file(
            &export_file,
            files.export_bytes.len() as u64,
            &files.export_sha256,
            cancel,
        )?;
        verify_file(
            &metadata_file,
            files.metadata_bytes.len() as u64,
            &files.metadata_sha256,
            cancel,
        )?;
        Ok(())
    }

    pub(super) fn list_backups(
        store: &WindowsBackupStore,
    ) -> Result<Vec<BackupSummary>, PlatformError> {
        let root = match fs::metadata(&store.root) {
            Ok(metadata) if metadata.is_dir() && !is_reparse_point(&metadata) => store.root.clone(),
            Ok(_) => return Err(PlatformError::BackupRootUnavailable),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(PlatformError::BackupRootUnavailable),
        };
        ensure_no_reparse_ancestors(&root, false)?;
        let mut summaries = Vec::new();
        let entries = fs::read_dir(&root).map_err(|_| PlatformError::BackupIo)?;
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_valid_backup_id(&name) {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() || is_reparse_point(&metadata) {
                continue;
            }
            let Ok(manifest) = read_manifest_file(&path, &name, &store.limits) else {
                continue;
            };
            summaries.push(manifest.summary());
        }
        summaries
            .sort_by(|left, right| (right.created_at, &right.id).cmp(&(left.created_at, &left.id)));
        Ok(summaries)
    }

    pub(super) fn load_manifest(
        store: &WindowsBackupStore,
        backup_id: &str,
    ) -> Result<BackupManifest, PlatformError> {
        validate_backup_directory(store, backup_id)?;
        let path = store.root.join(backup_id);
        read_manifest_file(&path, backup_id, &store.limits)
    }

    pub(super) fn prepare_restore(
        store: &WindowsBackupStore,
        backup_id: &str,
    ) -> Result<RestorePlan, PlatformError> {
        let (manifest, _backup_dir) = load_verified(store, backup_id)?;
        let mut items = Vec::with_capacity(manifest.entries.len());
        for entry in &manifest.entries {
            let exists = target_exists(&entry.target)?;
            items.push(RestorePlanItem {
                target: entry.target.clone(),
                exists,
            });
        }
        Ok(RestorePlan { manifest, items })
    }

    pub(super) fn restore(
        store: &WindowsBackupStore,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        let (manifest, backup_dir) = load_verified(store, backup_id)?;
        let entries = manifest.entries.iter().collect::<Vec<_>>();
        restore_entries(store, backup_id, &backup_dir, &entries, overwrite_existing)
    }

    pub(super) fn restore_selected(
        store: &WindowsBackupStore,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        if targets.is_empty() {
            return Err(PlatformError::BackupInvalidRequest);
        }
        let (manifest, backup_dir) = load_verified(store, backup_id)?;
        let mut entries = Vec::with_capacity(targets.len());
        for target in targets {
            let Some(entry) = manifest
                .entries
                .iter()
                .find(|entry| &entry.target == target)
            else {
                return Err(PlatformError::BackupInvalidRequest);
            };
            if entries
                .iter()
                .any(|selected: &&BackupEntry| &selected.target == target)
            {
                return Err(PlatformError::BackupInvalidRequest);
            }
            entries.push(entry);
        }
        restore_entries(store, backup_id, &backup_dir, &entries, overwrite_existing)
    }

    fn restore_entries(
        store: &WindowsBackupStore,
        backup_id: &str,
        backup_dir: &Path,
        entries: &[&BackupEntry],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, PlatformError> {
        for entry in entries {
            validate_target(store, &entry.target)?;
            if !overwrite_existing && target_exists(&entry.target)? {
                return Err(PlatformError::BackupTargetExists);
            }
        }
        let mut overwritten_count = 0usize;
        for entry in entries {
            let existed = target_exists(&entry.target)?;
            restore_entry(store, backup_dir, entry, overwrite_existing)?;
            if existed {
                overwritten_count += 1;
            }
        }
        Ok(RestoreReport {
            backup_id: backup_id.to_string(),
            restored_count: entries.len(),
            overwritten_count,
        })
    }

    pub(super) fn delete_backup(
        store: &WindowsBackupStore,
        backup_id: &str,
    ) -> Result<(), PlatformError> {
        validate_backup_directory(store, backup_id)?;
        let path = store.root.join(backup_id);
        remove_path(&path)
    }

    fn validate_backup_directory(
        store: &WindowsBackupStore,
        backup_id: &str,
    ) -> Result<(), PlatformError> {
        if !is_valid_backup_id(backup_id) {
            return Err(PlatformError::BackupInvalidRequest);
        }
        let root_metadata = fs::symlink_metadata(&store.root).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                PlatformError::BackupNotFound
            } else {
                PlatformError::BackupRootUnavailable
            }
        })?;
        if !root_metadata.is_dir() || is_reparse_point(&root_metadata) {
            return Err(PlatformError::BackupRootUnavailable);
        }
        ensure_no_reparse_ancestors(&store.root, false)?;
        let path = store.root.join(backup_id);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                PlatformError::BackupNotFound
            } else {
                PlatformError::BackupIo
            }
        })?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupInvalidManifest);
        }
        Ok(())
    }

    fn read_manifest_file(
        backup_dir: &Path,
        expected_id: &str,
        limits: &BackupLimits,
    ) -> Result<BackupManifest, PlatformError> {
        let bytes = read_limited_file(
            &backup_dir.join(BACKUP_MANIFEST_FILE),
            limits.max_manifest_bytes,
            PlatformError::BackupInvalidManifest,
        )?;
        let manifest: BackupManifest =
            serde_json::from_slice(&bytes).map_err(|_| PlatformError::BackupInvalidManifest)?;
        validate_manifest(&manifest).map_err(|_| PlatformError::BackupInvalidManifest)?;
        if manifest.id != expected_id {
            return Err(PlatformError::BackupInvalidManifest);
        }
        Ok(manifest)
    }

    fn load_verified(
        store: &WindowsBackupStore,
        backup_id: &str,
    ) -> Result<(BackupManifest, PathBuf), PlatformError> {
        validate_backup_directory(store, backup_id)?;
        let backup_dir = store.root.join(backup_id);
        let manifest = read_manifest_file(&backup_dir, backup_id, &store.limits)?;
        for entry in &manifest.entries {
            validate_target(store, &entry.target)?;
            verify_payload(&backup_dir, entry, &store.limits)?;
        }
        Ok((manifest, backup_dir))
    }

    fn verify_payload(
        backup_dir: &Path,
        entry: &BackupEntry,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        match (&entry.target, &entry.payload) {
            (
                LeftoverTarget::FileSystem(_),
                BackupPayload::File {
                    stored_path,
                    size_bytes,
                    sha256,
                    ..
                },
            ) => {
                let path = stored_path_path(backup_dir, stored_path)?;
                verify_file(&path, *size_bytes, sha256, None)
                    .map_err(|_| PlatformError::BackupCorrupt)
            }
            (
                LeftoverTarget::FileSystem(_),
                BackupPayload::Directory {
                    stored_path,
                    size_bytes,
                    sha256,
                    file_count,
                    directory_count,
                    ..
                },
            ) => {
                let path = stored_path_path(backup_dir, stored_path)?;
                let expectation = DirectoryExpectation {
                    sha256: sha256.clone(),
                    size_bytes: *size_bytes,
                    file_count: *file_count,
                    directory_count: *directory_count,
                };
                verify_directory(&path, &expectation, limits, None)
                    .map_err(|_| PlatformError::BackupCorrupt)
            }
            (
                LeftoverTarget::RegistryKey(key),
                BackupPayload::RegistryKey {
                    export_path,
                    metadata_path,
                    export_sha256,
                    metadata_sha256,
                    size_bytes,
                    value_count,
                    subkey_count,
                },
            ) => {
                let (export_bytes, metadata_bytes) = read_registry_payload(
                    backup_dir,
                    export_path,
                    metadata_path,
                    export_sha256,
                    metadata_sha256,
                    *size_bytes,
                    limits,
                )?;
                let metadata: RegistryKeyBackup = serde_json::from_slice(&metadata_bytes)
                    .map_err(|_| PlatformError::BackupCorrupt)?;
                if metadata.hive != key.hive
                    || metadata.view != key.view
                    || normalize_registry_path(&metadata.path) != key.normalized_path()
                    || metadata.value_count() != *value_count
                    || metadata.subkey_count() != *subkey_count
                {
                    return Err(PlatformError::BackupCorrupt);
                }
                let rendered = encode_reg_export(&render_registry_key_export(&metadata));
                if rendered != export_bytes {
                    return Err(PlatformError::BackupCorrupt);
                }
                Ok(())
            }
            (
                LeftoverTarget::RegistryValue {
                    key,
                    name: target_name,
                },
                BackupPayload::RegistryValue {
                    export_path,
                    metadata_path,
                    export_sha256,
                    metadata_sha256,
                    size_bytes,
                },
            ) => {
                let (export_bytes, metadata_bytes) = read_registry_payload(
                    backup_dir,
                    export_path,
                    metadata_path,
                    export_sha256,
                    metadata_sha256,
                    *size_bytes,
                    limits,
                )?;
                let metadata: RegistryValueBackup = serde_json::from_slice(&metadata_bytes)
                    .map_err(|_| PlatformError::BackupCorrupt)?;
                if metadata.hive != key.hive
                    || metadata.view != key.view
                    || normalize_registry_path(&metadata.path) != key.normalized_path()
                    || metadata.value.name != *target_name
                {
                    return Err(PlatformError::BackupCorrupt);
                }
                let rendered = encode_reg_export(&render_registry_value_export(&metadata));
                if rendered != export_bytes {
                    return Err(PlatformError::BackupCorrupt);
                }
                Ok(())
            }
            _ => Err(PlatformError::BackupInvalidManifest),
        }
    }

    fn read_registry_payload(
        backup_dir: &Path,
        export_path: &str,
        metadata_path: &str,
        export_sha256: &str,
        metadata_sha256: &str,
        size_bytes: u64,
        limits: &BackupLimits,
    ) -> Result<(Vec<u8>, Vec<u8>), PlatformError> {
        let export = stored_path_path(backup_dir, export_path)?;
        let metadata = stored_path_path(backup_dir, metadata_path)?;
        let export_bytes = read_limited_file(
            &export,
            limits.max_metadata_bytes,
            PlatformError::BackupCorrupt,
        )?;
        let metadata_bytes = read_limited_file(
            &metadata,
            limits.max_metadata_bytes,
            PlatformError::BackupCorrupt,
        )?;
        if export_bytes.len() as u64 + metadata_bytes.len() as u64 != size_bytes
            || sha256_hex(&export_bytes) != export_sha256
            || sha256_hex(&metadata_bytes) != metadata_sha256
        {
            return Err(PlatformError::BackupCorrupt);
        }
        Ok((export_bytes, metadata_bytes))
    }

    fn stored_path_path(backup_dir: &Path, stored_path: &str) -> Result<PathBuf, PlatformError> {
        if !is_valid_stored_path(stored_path) {
            return Err(PlatformError::BackupInvalidManifest);
        }
        let mut path = backup_dir.to_path_buf();
        for segment in stored_path.split('/') {
            path.push(segment);
            let metadata = fs::symlink_metadata(&path).map_err(|_| PlatformError::BackupCorrupt)?;
            if is_reparse_point(&metadata) {
                return Err(PlatformError::BackupCorrupt);
            }
        }
        Ok(path)
    }

    fn restore_entry(
        store: &WindowsBackupStore,
        backup_dir: &Path,
        entry: &BackupEntry,
        overwrite_existing: bool,
    ) -> Result<(), PlatformError> {
        match (&entry.target, &entry.payload) {
            (LeftoverTarget::FileSystem(path), BackupPayload::File { stored_path, .. }) => {
                let source = stored_path_path(backup_dir, stored_path)?;
                restore_filesystem(
                    &source,
                    path,
                    entry.payload.clone(),
                    overwrite_existing,
                    &store.limits,
                )
            }
            (LeftoverTarget::FileSystem(path), BackupPayload::Directory { stored_path, .. }) => {
                let source = stored_path_path(backup_dir, stored_path)?;
                restore_filesystem(
                    &source,
                    path,
                    entry.payload.clone(),
                    overwrite_existing,
                    &store.limits,
                )
            }
            (
                LeftoverTarget::RegistryKey(key),
                BackupPayload::RegistryKey { metadata_path, .. },
            ) => {
                let metadata_file = stored_path_path(backup_dir, metadata_path)?;
                let bytes = read_limited_file(
                    &metadata_file,
                    store.limits.max_metadata_bytes,
                    PlatformError::BackupCorrupt,
                )?;
                let backup: RegistryKeyBackup =
                    serde_json::from_slice(&bytes).map_err(|_| PlatformError::BackupCorrupt)?;
                restore_registry_key(key, &backup, overwrite_existing, &store.limits)
            }
            (
                LeftoverTarget::RegistryValue { key, name },
                BackupPayload::RegistryValue { metadata_path, .. },
            ) => {
                let metadata_file = stored_path_path(backup_dir, metadata_path)?;
                let bytes = read_limited_file(
                    &metadata_file,
                    store.limits.max_metadata_bytes,
                    PlatformError::BackupCorrupt,
                )?;
                let backup: RegistryValueBackup =
                    serde_json::from_slice(&bytes).map_err(|_| PlatformError::BackupCorrupt)?;
                if backup.hive != key.hive
                    || backup.view != key.view
                    || normalize_registry_path(&backup.path) != key.normalized_path()
                    || backup.value.name != *name
                {
                    return Err(PlatformError::BackupCorrupt);
                }
                set_registry_value(key, &backup.value)?;
                verify_value_restored(key, &backup.value, &store.limits)
            }
            _ => Err(PlatformError::BackupInvalidManifest),
        }
    }

    fn restore_filesystem(
        source: &Path,
        target: &Path,
        payload: BackupPayload,
        overwrite_existing: bool,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        let source_metadata =
            fs::symlink_metadata(source).map_err(|_| PlatformError::BackupCorrupt)?;
        if is_reparse_point(&source_metadata) {
            return Err(PlatformError::BackupCorrupt);
        }
        ensure_no_reparse_ancestors(target, false)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|_| PlatformError::BackupIo)?;
        }
        ensure_no_reparse_ancestors(target, false)?;

        let existed = match fs::symlink_metadata(target) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(PlatformError::BackupUnsafeTarget);
                }
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return Err(PlatformError::BackupIo),
        };
        if existed && !overwrite_existing {
            return Err(PlatformError::BackupTargetExists);
        }

        let old_path = if existed {
            let path = unique_sibling(target, "unis-old")?;
            fs::rename(target, &path).map_err(|_| PlatformError::BackupIo)?;
            Some(path)
        } else {
            None
        };
        let temp_path = unique_sibling(target, "unis-new")?;

        let build = build_restored_path(source, &temp_path, &payload, limits);
        if let Err(error) = build {
            let _ = remove_path(&temp_path);
            if let Some(old) = &old_path {
                let _ = fs::rename(old, target);
            }
            return Err(error);
        }
        if fs::rename(&temp_path, target).is_err() {
            let _ = remove_path(&temp_path);
            if let Some(old) = &old_path {
                let _ = fs::rename(old, target);
            }
            return Err(PlatformError::BackupIo);
        }

        let verified = match &payload {
            BackupPayload::File {
                size_bytes, sha256, ..
            } => verify_file(target, *size_bytes, sha256, None),
            BackupPayload::Directory {
                sha256,
                size_bytes,
                file_count,
                directory_count,
                ..
            } => verify_directory(
                target,
                &DirectoryExpectation {
                    sha256: sha256.clone(),
                    size_bytes: *size_bytes,
                    file_count: *file_count,
                    directory_count: *directory_count,
                },
                limits,
                None,
            ),
            _ => Err(PlatformError::BackupInvalidManifest),
        };
        if verified.is_err() {
            let _ = remove_path(target);
            if let Some(old) = &old_path {
                let _ = fs::rename(old, target);
            }
            return Err(PlatformError::BackupCorrupt);
        }
        if let Some(old) = old_path {
            remove_path(&old)?;
        }
        Ok(())
    }

    fn build_restored_path(
        source: &Path,
        destination: &Path,
        payload: &BackupPayload,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        match payload {
            BackupPayload::File {
                size_bytes,
                sha256,
                modified_unix,
                ..
            } => {
                copy_file_with_metadata(source, destination, None)?;
                verify_file(destination, *size_bytes, sha256, None)?;
                if let Some(seconds) = modified_unix {
                    set_modified_unix(destination, *seconds)?;
                }
                Ok(())
            }
            BackupPayload::Directory {
                sha256,
                size_bytes,
                file_count,
                directory_count,
                ..
            } => {
                copy_directory_tree(source, destination, limits, None)?;
                verify_directory(
                    destination,
                    &DirectoryExpectation {
                        sha256: sha256.clone(),
                        size_bytes: *size_bytes,
                        file_count: *file_count,
                        directory_count: *directory_count,
                    },
                    limits,
                    None,
                )
            }
            _ => Err(PlatformError::BackupInvalidManifest),
        }
    }

    fn unique_sibling(target: &Path, tag: &str) -> Result<PathBuf, PlatformError> {
        let parent = target.parent().ok_or(PlatformError::BackupUnsafeTarget)?;
        let name = target
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or(PlatformError::BackupIo)?;
        for _ in 0..32 {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{name}.{tag}-{}-{counter}", std::process::id()));
            match fs::symlink_metadata(&candidate) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
                Ok(_) => continue,
                Err(_) => return Err(PlatformError::BackupIo),
            }
        }
        Err(PlatformError::BackupIo)
    }

    fn target_exists(target: &LeftoverTarget) -> Result<bool, PlatformError> {
        match target {
            LeftoverTarget::FileSystem(path) => match fs::symlink_metadata(path) {
                Ok(_) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(_) => Err(PlatformError::BackupIo),
            },
            LeftoverTarget::RegistryKey(key) => registry_key_exists(key),
            LeftoverTarget::RegistryValue { key, name } => registry_value_exists(key, name),
        }
    }

    fn delete_registry_key(key: &RegistryKeyRef) -> Result<(), PlatformError> {
        let normalized = key
            .normalized_path()
            .ok_or(PlatformError::BackupUnsafeTarget)?;
        let Some((parent_path, leaf)) = normalized.rsplit_once('\\') else {
            return Err(PlatformError::BackupUnsafeTarget);
        };
        let parent = open_registry_key_with(
            key.hive,
            parent_path,
            KEY_READ | KEY_WRITE | KEY_DELETE | view_access(key.view),
        )?;
        let Some(parent) = parent else {
            return Ok(());
        };
        let leaf_wide = wide(leaf);
        // SAFETY: the parent handle is open for delete access and `leaf_wide`
        // is a NUL-terminated subkey name for the duration of the call.
        let code = unsafe { RegDeleteTreeW(parent.0, PCWSTR(leaf_wide.as_ptr())) };
        if !matches!(
            code,
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
        ) {
            return Err(PlatformError::BackupRegistry { code: code.0 });
        }
        // SAFETY: the parent handle was opened in the requested view, and
        // `leaf_wide` is a NUL-terminated child key name.
        let code = unsafe {
            RegDeleteKeyExW(
                parent.0,
                PCWSTR(leaf_wide.as_ptr()),
                view_flag(key.view),
                None,
            )
        };
        if matches!(
            code,
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
        ) {
            Ok(())
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn delete_registry_value(key: &RegistryKeyRef, name: &str) -> Result<(), PlatformError> {
        let owned = open_registry_key_with(
            key.hive,
            &key.path,
            KEY_READ | KEY_SET_VALUE | view_access(key.view),
        )?;
        let Some(owned) = owned else {
            return Ok(());
        };
        let name_wide = wide(name);
        // SAFETY: the key handle is open for value writes and `name_wide` is a
        // NUL-terminated value name.
        let code = unsafe { RegDeleteValueW(owned.0, PCWSTR(name_wide.as_ptr())) };
        if matches!(code, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn restore_registry_key(
        key: &RegistryKeyRef,
        backup: &RegistryKeyBackup,
        overwrite_existing: bool,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        if backup.hive != key.hive
            || backup.view != key.view
            || normalize_registry_path(&backup.path) != key.normalized_path()
        {
            return Err(PlatformError::BackupCorrupt);
        }
        if registry_key_exists(key)? {
            if !overwrite_existing {
                return Err(PlatformError::BackupTargetExists);
            }
            delete_registry_key(key)?;
        }
        let owned = create_registry_key(key)?;
        write_registry_key_children(&owned, backup, limits)?;
        let mut state = RegistryCaptureState {
            entries: 0,
            estimated_bytes: 0,
            limits: *limits,
        };
        let actual = read_registry_key_tree(key, &key.path, 0, &mut state, None)?
            .ok_or(PlatformError::BackupCorrupt)?;
        if !registry_key_matches(backup, &actual) {
            return Err(PlatformError::BackupCorrupt);
        }
        Ok(())
    }

    fn merge_registry_key_backup(
        backup: &RegistryKeyBackup,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        let key = RegistryKeyRef::new(backup.hive, backup.view, backup.path.clone());
        let owned = create_registry_key(&key)?;
        write_registry_key_children(&owned, backup, limits)
    }

    fn write_registry_key_children(
        key: &OwnedKey,
        backup: &RegistryKeyBackup,
        _limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        for value in &backup.values {
            set_value_on_handle(key.0, value)?;
        }
        for subkey in &backup.subkeys {
            let name = subkey
                .path
                .rsplit('\\')
                .next()
                .filter(|name| !name.is_empty())
                .ok_or(PlatformError::BackupCorrupt)?;
            let name_wide = wide(name);
            let mut child = HKEY::default();
            let access = KEY_READ | KEY_WRITE;
            // SAFETY: `name_wide` is NUL-terminated, `key.0` is an open parent
            // handle in the captured view, and `child` is valid for output.
            let code = unsafe {
                RegCreateKeyExW(
                    key.0,
                    PCWSTR(name_wide.as_ptr()),
                    None,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    access,
                    None,
                    &raw mut child,
                    None,
                )
            };
            if code != ERROR_SUCCESS {
                return Err(PlatformError::BackupRegistry { code: code.0 });
            }
            let child = OwnedKey(child);
            write_registry_key_children(&child, subkey, _limits)?;
        }
        Ok(())
    }

    fn set_registry_value(
        key: &RegistryKeyRef,
        record: &RegistryValueRecord,
    ) -> Result<(), PlatformError> {
        let owned = create_registry_key(key)?;
        set_value_on_handle(owned.0, record)
    }

    fn set_value_on_handle(
        handle: HKEY,
        record: &RegistryValueRecord,
    ) -> Result<(), PlatformError> {
        let name_wide = wide(&record.name);
        let data = (!record.data.is_empty()).then_some(record.data.as_slice());
        // SAFETY: `handle` is open for writing and both the NUL-terminated
        // name and optional data slice live for the duration of the call.
        let code = unsafe {
            RegSetValueExW(
                handle,
                PCWSTR(name_wide.as_ptr()),
                None,
                REG_VALUE_TYPE(record.value_type),
                data,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn verify_value_restored(
        key: &RegistryKeyRef,
        record: &RegistryValueRecord,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        let normalized = key
            .normalized_path()
            .ok_or(PlatformError::BackupUnsafeTarget)?;
        let owned = open_registry_key_for(key, KEY_READ)?.ok_or(PlatformError::BackupCorrupt)?;
        let actual = read_named_value(&owned, &record.name, &normalized, limits)?
            .ok_or(PlatformError::BackupCorrupt)?;
        if actual == (record.value_type, record.data.clone()) {
            Ok(())
        } else {
            Err(PlatformError::BackupCorrupt)
        }
    }

    fn registry_key_exists(key: &RegistryKeyRef) -> Result<bool, PlatformError> {
        let path = wide(key.path.trim_matches('\\'));
        let mut handle = HKEY::default();
        // SAFETY: `path` is NUL-terminated and `handle` is a valid out pointer.
        let code = unsafe {
            RegOpenKeyExW(
                hive_root(key.hive),
                PCWSTR(path.as_ptr()),
                None,
                KEY_READ | view_access(key.view),
                &raw mut handle,
            )
        };
        if code == ERROR_SUCCESS {
            let owned = OwnedKey(handle);
            drop(owned);
            Ok(true)
        } else if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            Ok(false)
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn registry_value_exists(key: &RegistryKeyRef, name: &str) -> Result<bool, PlatformError> {
        let Some(owned) = open_registry_key_for(key, KEY_READ)? else {
            return Ok(false);
        };
        let name_wide = wide(name);
        let mut size = 0u32;
        // SAFETY: `name_wide` is NUL-terminated and the output pointer is valid;
        // a null data pointer only asks whether the value exists and its size.
        let code = unsafe {
            RegQueryValueExW(
                owned.0,
                PCWSTR(name_wide.as_ptr()),
                None,
                None,
                None,
                Some(&raw mut size),
            )
        };
        if code == ERROR_SUCCESS {
            Ok(true)
        } else if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            Ok(false)
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn create_registry_key(key: &RegistryKeyRef) -> Result<OwnedKey, PlatformError> {
        let path = wide(key.path.trim_matches('\\'));
        let mut handle = HKEY::default();
        let access = KEY_READ | KEY_WRITE | view_access(key.view);
        // SAFETY: the path is NUL-terminated and `handle` is a valid output
        // pointer; no security attributes or disposition are requested.
        let code = unsafe {
            RegCreateKeyExW(
                hive_root(key.hive),
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &raw mut handle,
                None,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(OwnedKey(handle))
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn read_registry_key_tree(
        key: &RegistryKeyRef,
        normalized: &str,
        depth: usize,
        state: &mut RegistryCaptureState,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<Option<RegistryKeyBackup>, PlatformError> {
        check_cancelled(cancel)?;
        let Some(owned) = open_registry_key_for(key, KEY_READ)? else {
            return Ok(None);
        };
        consume_registry_entry(state)?;
        state.estimated_bytes = state
            .estimated_bytes
            .saturating_add(64)
            .saturating_add(normalized.len() as u64);
        if state.estimated_bytes > state.limits.max_metadata_bytes as u64 {
            return Err(PlatformError::BackupTooLarge);
        }
        let mut values = Vec::new();
        for name in enumerate_value_names(&owned, normalized, &state.limits)? {
            check_cancelled(cancel)?;
            consume_registry_entry(state)?;
            let record = read_named_value(&owned, &name, normalized, &state.limits)?
                .ok_or(PlatformError::BackupRegistry { code: 2 })?;
            state.estimated_bytes = state
                .estimated_bytes
                .saturating_add((record.1.len() as u64).saturating_mul(5))
                .saturating_add(name.len() as u64)
                .saturating_add(32);
            if state.estimated_bytes > state.limits.max_metadata_bytes as u64 {
                return Err(PlatformError::BackupTooLarge);
            }
            values.push(RegistryValueRecord {
                name,
                value_type: record.0,
                data: record.1,
            });
        }
        values.sort_by(|left, right| {
            (left.name.to_lowercase(), &left.name).cmp(&(right.name.to_lowercase(), &right.name))
        });
        let subkey_names = enumerate_subkey_names(&owned, normalized, &state.limits)?;
        if !subkey_names.is_empty() && depth >= state.limits.max_registry_depth {
            return Err(PlatformError::BackupTooLarge);
        }
        let mut subkeys = Vec::with_capacity(subkey_names.len());
        for name in subkey_names {
            check_cancelled(cancel)?;
            if name.contains(['\\', '/', '\0']) {
                return Err(PlatformError::BackupInvalidRequest);
            }
            let child_path = format!(r"{}\{}", key.path.trim_matches('\\'), name);
            let child_key = RegistryKeyRef::new(key.hive, key.view, child_path);
            let normalized_child = normalize_registry_path(&child_key.path)
                .ok_or(PlatformError::BackupInvalidRequest)?;
            let child =
                read_registry_key_tree(&child_key, &normalized_child, depth + 1, state, cancel)?
                    .ok_or(PlatformError::BackupRegistry { code: 2 })?;
            subkeys.push(child);
        }
        subkeys.sort_by(|left, right| {
            (left.path.to_lowercase(), &left.path).cmp(&(right.path.to_lowercase(), &right.path))
        });
        Ok(Some(RegistryKeyBackup {
            hive: key.hive,
            view: key.view,
            path: key.path.trim_matches('\\').to_string(),
            values,
            subkeys,
        }))
    }

    fn consume_registry_entry(state: &mut RegistryCaptureState) -> Result<(), PlatformError> {
        if state.entries >= state.limits.max_registry_entries {
            return Err(PlatformError::BackupTooLarge);
        }
        state.entries += 1;
        Ok(())
    }

    fn enumerate_value_names(
        key: &OwnedKey,
        _key_label: &str,
        limits: &BackupLimits,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = vec![0u16; 16_384];
        let mut index = 0u32;
        loop {
            let mut length = buffer.len() as u32;
            // SAFETY: the buffer has `length` writable UTF-16 slots and all
            // optional output pointers are null.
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
                    .map_err(|_| PlatformError::BackupInvalidRequest)?;
                names.push(name);
                index += 1;
                if names.len() > limits.max_registry_entries {
                    return Err(PlatformError::BackupTooLarge);
                }
            } else if code == ERROR_MORE_DATA {
                let required = length as usize + 1;
                if required > MAX_VALUE_NAME_CHARS || required <= buffer.len() {
                    return Err(PlatformError::BackupInvalidRequest);
                }
                buffer.resize(required, 0);
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(PlatformError::BackupRegistry { code: code.0 });
            }
        }
        Ok(names)
    }

    fn enumerate_subkey_names(
        key: &OwnedKey,
        _key_label: &str,
        limits: &BackupLimits,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_CHARS];
        let mut index = 0u32;
        loop {
            let mut length = KEY_NAME_CHARS as u32;
            // SAFETY: `buffer` has capacity for `length` UTF-16 slots and every
            // optional output pointer is null.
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
                    .map_err(|_| PlatformError::BackupInvalidRequest)?;
                names.push(name);
                index += 1;
                if names.len() > limits.max_registry_entries {
                    return Err(PlatformError::BackupTooLarge);
                }
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(PlatformError::BackupRegistry { code: code.0 });
            }
        }
        Ok(names)
    }

    fn read_named_value(
        key: &OwnedKey,
        name: &str,
        _key_label: &str,
        limits: &BackupLimits,
    ) -> Result<Option<(u32, Vec<u8>)>, PlatformError> {
        let name_wide = wide(name);
        let mut value_type = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        // SAFETY: the value name is NUL-terminated, both output pointers are
        // valid, and a null data pointer requests the required size.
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
        if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(PlatformError::BackupRegistry { code: code.0 });
        }
        let byte_length = size as usize;
        if byte_length > limits.max_registry_value_bytes {
            return Err(PlatformError::BackupTooLarge);
        }
        let mut data = vec![0u8; byte_length];
        if byte_length > 0 {
            let mut actual = size;
            // SAFETY: `data` has `actual` writable bytes and the name pointer
            // remains valid for the duration of the call.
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
                return Err(PlatformError::BackupRegistry { code: code.0 });
            }
            if actual as usize > data.len() {
                return Err(PlatformError::BackupInvalidRequest);
            }
            data.truncate(actual as usize);
        }
        Ok(Some((value_type.0, data)))
    }

    fn open_registry_key_for(
        key: &RegistryKeyRef,
        base_access: REG_SAM_FLAGS,
    ) -> Result<Option<OwnedKey>, PlatformError> {
        open_registry_key_with(key.hive, &key.path, base_access | view_access(key.view))
    }

    fn open_registry_key_with(
        hive: RegistryHive,
        path: &str,
        access: REG_SAM_FLAGS,
    ) -> Result<Option<OwnedKey>, PlatformError> {
        let path = wide(path);
        let mut handle = HKEY::default();
        // SAFETY: `path` is NUL-terminated, `handle` is a valid out pointer and
        // the predefined root handle is valid for this call.
        let code = unsafe {
            RegOpenKeyExW(
                hive_root(hive),
                PCWSTR(path.as_ptr()),
                None,
                access,
                &raw mut handle,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(Some(OwnedKey(handle)))
        } else if matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            Ok(None)
        } else {
            Err(PlatformError::BackupRegistry { code: code.0 })
        }
    }

    fn view_access(view: RegistryView) -> REG_SAM_FLAGS {
        match view {
            RegistryView::Registry64 => KEY_WOW64_64KEY,
            RegistryView::Registry32 => KEY_WOW64_32KEY,
        }
    }

    fn view_flag(view: RegistryView) -> u32 {
        view_access(view).0
    }

    fn hive_root(hive: RegistryHive) -> HKEY {
        match hive {
            RegistryHive::CurrentUser => HKEY_CURRENT_USER,
            RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
        }
    }

    fn registry_key_matches(expected: &RegistryKeyBackup, actual: &RegistryKeyBackup) -> bool {
        if expected.hive != actual.hive
            || expected.view != actual.view
            || normalize_registry_path(&expected.path) != normalize_registry_path(&actual.path)
            || expected.values.len() != actual.values.len()
            || expected.subkeys.len() != actual.subkeys.len()
        {
            return false;
        }
        let values_match = expected
            .values
            .iter()
            .zip(&actual.values)
            .all(|(left, right)| {
                left.name == right.name
                    && left.value_type == right.value_type
                    && left.data == right.data
            });
        values_match
            && expected
                .subkeys
                .iter()
                .zip(&actual.subkeys)
                .all(|(left, right)| registry_key_matches(left, right))
    }

    fn encode_reg_export(text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(2 + text.len() * 2);
        bytes.extend_from_slice(&[0xff, 0xfe]);
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    fn inspect_directory(
        root: &Path,
        limits: &BackupLimits,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<LimitedDirectory, PlatformError> {
        check_cancelled(cancel)?;
        let metadata = fs::symlink_metadata(root).map_err(|_| PlatformError::BackupIo)?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        let mut state = DirectoryState {
            entries: 0,
            limits: *limits,
        };
        let mut items = Vec::new();
        let mut size_bytes = 0u64;
        let mut file_count = 0u64;
        let mut directory_count = 0u64;
        inspect_directory_children(
            root,
            root,
            0,
            &mut state,
            &mut items,
            &mut size_bytes,
            &mut file_count,
            &mut directory_count,
            cancel,
        )?;
        Ok(LimitedDirectory {
            items,
            size_bytes,
            file_count,
            directory_count,
            modified_unix: modified_unix(&metadata),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn inspect_directory_children(
        root: &Path,
        directory: &Path,
        depth: usize,
        state: &mut DirectoryState,
        items: &mut Vec<TreeItem>,
        size_bytes: &mut u64,
        file_count: &mut u64,
        directory_count: &mut u64,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let mut children = fs::read_dir(directory)
            .map_err(|_| PlatformError::BackupIo)?
            .map(|entry| {
                entry
                    .map(|entry| entry.path())
                    .map_err(|_| PlatformError::BackupIo)
            })
            .collect::<Result<Vec<_>, _>>()?;
        children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
        if !children.is_empty() && depth >= state.limits.max_depth {
            return Err(PlatformError::BackupTooLarge);
        }
        for child in children {
            check_cancelled(cancel)?;
            if state.entries >= state.limits.max_entries {
                return Err(PlatformError::BackupTooLarge);
            }
            state.entries += 1;
            let metadata = fs::symlink_metadata(&child).map_err(|_| PlatformError::BackupIo)?;
            if is_reparse_point(&metadata) {
                return Err(PlatformError::BackupUnsafeTarget);
            }
            let relative = child
                .strip_prefix(root)
                .map_err(|_| PlatformError::BackupIo)?
                .to_str()
                .ok_or(PlatformError::BackupInvalidRequest)?
                .replace('\\', "/");
            if metadata.is_dir() {
                *directory_count += 1;
                items.push(TreeItem {
                    relative_path: relative,
                    kind: BackupFileKind::Directory,
                    size_bytes: 0,
                    sha256: None,
                });
                inspect_directory_children(
                    root,
                    &child,
                    depth + 1,
                    state,
                    items,
                    size_bytes,
                    file_count,
                    directory_count,
                    cancel,
                )?;
            } else if metadata.is_file() {
                let (size, hash) = hash_file(&child, cancel)?;
                *file_count += 1;
                *size_bytes = size_bytes.saturating_add(size);
                items.push(TreeItem {
                    relative_path: relative,
                    kind: BackupFileKind::File,
                    size_bytes: size,
                    sha256: Some(hex_decode_hash(&hash)?),
                });
            } else {
                return Err(PlatformError::BackupUnsafeTarget);
            }
        }
        Ok(())
    }

    fn verify_file(
        path: &Path,
        size_bytes: u64,
        sha256: &str,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let metadata = fs::symlink_metadata(path).map_err(|_| PlatformError::BackupIo)?;
        if !metadata.is_file() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupIo);
        }
        let (actual_size, actual_hash) = hash_file(path, cancel)?;
        if actual_size != size_bytes || actual_hash != sha256 {
            return Err(PlatformError::BackupIo);
        }
        Ok(())
    }

    fn verify_directory(
        path: &Path,
        expectation: &DirectoryExpectation,
        limits: &BackupLimits,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        let inspection = inspect_directory(path, limits, cancel)?;
        if inspection.size_bytes != expectation.size_bytes
            || inspection.file_count != expectation.file_count
            || inspection.directory_count != expectation.directory_count
            || directory_tree_digest(&inspection.items) != expectation.sha256
        {
            return Err(PlatformError::BackupIo);
        }
        Ok(())
    }

    fn hash_file(
        path: &Path,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(u64, String), PlatformError> {
        check_cancelled(cancel)?;
        let mut file = File::open(path).map_err(|_| PlatformError::BackupIo)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; IO_COPY_BUFFER];
        let mut size = 0u64;
        loop {
            check_cancelled(cancel)?;
            let read = file
                .read(&mut buffer)
                .map_err(|_| PlatformError::BackupIo)?;
            if read == 0 {
                break;
            }
            size = size.saturating_add(read as u64);
            hasher.update(&buffer[..read]);
        }
        Ok((size, hex_encode(&hasher.finalize())))
    }

    fn hex_decode_hash(value: &str) -> Result<[u8; 32], PlatformError> {
        if value.len() != 64 {
            return Err(PlatformError::BackupInvalidRequest);
        }
        let mut bytes = [0u8; 32];
        for (index, chunk) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let text =
                std::str::from_utf8(chunk).map_err(|_| PlatformError::BackupInvalidRequest)?;
            bytes[index] =
                u8::from_str_radix(text, 16).map_err(|_| PlatformError::BackupInvalidRequest)?;
        }
        Ok(bytes)
    }

    fn copy_file_with_metadata(
        source: &Path,
        destination: &Path,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let metadata = fs::symlink_metadata(source).map_err(|_| PlatformError::BackupIo)?;
        if !metadata.is_file() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        let mut input = File::open(source).map_err(|_| PlatformError::BackupIo)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|_| PlatformError::BackupIo)?;
        let result = (|| -> Result<(), PlatformError> {
            let mut buffer = [0u8; IO_COPY_BUFFER];
            loop {
                check_cancelled(cancel)?;
                let count = input
                    .read(&mut buffer)
                    .map_err(|_| PlatformError::BackupIo)?;
                if count == 0 {
                    break;
                }
                output
                    .write_all(&buffer[..count])
                    .map_err(|_| PlatformError::BackupIo)?;
            }
            output.sync_all().map_err(|_| PlatformError::BackupIo)?;
            if let Ok(modified) = metadata.modified() {
                output
                    .set_times(FileTimes::new().set_modified(modified))
                    .map_err(|_| PlatformError::BackupIo)?;
            }
            Ok(())
        })();
        drop(output);
        if result.is_err() {
            let _ = fs::remove_file(destination);
            return result;
        }
        let readonly = fs::metadata(source)
            .map(|metadata| metadata.permissions().readonly())
            .unwrap_or(false);
        if readonly {
            let mut permissions = fs::metadata(destination)
                .map_err(|_| PlatformError::BackupIo)?
                .permissions();
            permissions.set_readonly(true);
            fs::set_permissions(destination, permissions).map_err(|_| PlatformError::BackupIo)?;
        }
        Ok(())
    }

    fn copy_directory_tree(
        source: &Path,
        destination: &Path,
        limits: &BackupLimits,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let metadata = fs::symlink_metadata(source).map_err(|_| PlatformError::BackupIo)?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        fs::create_dir(destination).map_err(|_| PlatformError::BackupIo)?;
        let mut entries = 0usize;
        copy_directory_children(source, destination, 0, limits, &mut entries, cancel)
    }

    fn copy_directory_children(
        source: &Path,
        destination: &Path,
        depth: usize,
        limits: &BackupLimits,
        entries: &mut usize,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let mut children = fs::read_dir(source)
            .map_err(|_| PlatformError::BackupIo)?
            .map(|entry| {
                entry
                    .map(|entry| entry.path())
                    .map_err(|_| PlatformError::BackupIo)
            })
            .collect::<Result<Vec<_>, _>>()?;
        children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
        if !children.is_empty() && depth >= limits.max_depth {
            return Err(PlatformError::BackupTooLarge);
        }
        for child in children {
            check_cancelled(cancel)?;
            if *entries >= limits.max_entries {
                return Err(PlatformError::BackupTooLarge);
            }
            *entries += 1;
            let metadata = fs::symlink_metadata(&child).map_err(|_| PlatformError::BackupIo)?;
            if is_reparse_point(&metadata) {
                return Err(PlatformError::BackupUnsafeTarget);
            }
            let name = child.file_name().ok_or(PlatformError::BackupIo)?;
            let target = destination.join(name);
            if metadata.is_dir() {
                fs::create_dir(&target).map_err(|_| PlatformError::BackupIo)?;
                copy_directory_children(&child, &target, depth + 1, limits, entries, cancel)?;
            } else if metadata.is_file() {
                copy_file_with_metadata(&child, &target, cancel)?;
            } else {
                return Err(PlatformError::BackupUnsafeTarget);
            }
        }
        Ok(())
    }

    fn ensure_tree_removable(
        path: &Path,
        cancel: Option<&dyn BackupObserver>,
    ) -> Result<(), PlatformError> {
        ensure_tree_removable_with_fallback(path, cancel, &PlatformError::BackupIo)
    }

    fn ensure_tree_removable_with_fallback(
        path: &Path,
        cancel: Option<&dyn BackupObserver>,
        fallback: &PlatformError,
    ) -> Result<(), PlatformError> {
        check_cancelled(cancel)?;
        let metadata =
            fs::symlink_metadata(path).map_err(|error| io_error_to_platform(&error, fallback))?;
        if is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        if metadata.is_file() {
            if metadata.permissions().readonly() {
                return Ok(());
            }
            return probe_delete_access(path, fallback);
        }
        if !metadata.is_dir() {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        probe_delete_access(path, fallback)?;
        for entry in fs::read_dir(path).map_err(|error| io_error_to_platform(&error, fallback))? {
            check_cancelled(cancel)?;
            let entry = entry.map_err(|error| io_error_to_platform(&error, fallback))?;
            ensure_tree_removable_with_fallback(&entry.path(), cancel, fallback)?;
        }
        Ok(())
    }

    fn restore_path_overlay(
        source: &Path,
        destination: &Path,
        limits: &BackupLimits,
    ) -> Result<(), PlatformError> {
        let source_metadata = fs::symlink_metadata(source).map_err(|_| PlatformError::BackupIo)?;
        if is_reparse_point(&source_metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        if source_metadata.is_file() {
            if fs::symlink_metadata(destination).is_ok() {
                remove_file_force(destination)?;
            }
            return copy_file_with_metadata(source, destination, None);
        }
        if !source_metadata.is_dir() {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        match fs::symlink_metadata(destination) {
            Ok(metadata) => {
                if !metadata.is_dir() || is_reparse_point(&metadata) {
                    return Err(PlatformError::BackupUnsafeTarget);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(destination).map_err(|_| PlatformError::BackupIo)?;
            }
            Err(_) => return Err(PlatformError::BackupIo),
        }
        let mut entries = 0usize;
        let mut children = Vec::new();
        for entry in fs::read_dir(source).map_err(|_| PlatformError::BackupIo)? {
            let entry = entry.map_err(|_| PlatformError::BackupIo)?;
            children.push(entry.path());
        }
        children.sort();
        for child in children {
            if entries >= limits.max_entries {
                return Err(PlatformError::BackupTooLarge);
            }
            entries += 1;
            let name = child.file_name().ok_or(PlatformError::BackupIo)?;
            restore_path_overlay(&child, &destination.join(name), limits)?;
        }
        Ok(())
    }

    fn io_error_to_platform(error: &io::Error, fallback: &PlatformError) -> PlatformError {
        if error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(5) {
            PlatformError::AccessDenied
        } else {
            fallback.clone()
        }
    }

    fn probe_delete_access(path: &Path, fallback: &PlatformError) -> Result<(), PlatformError> {
        let wide = wide_path(path);
        // SAFETY: `wide` is NUL-terminated and lives for the call; no optional
        // pointers or template handle are supplied.
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                DELETE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        match result {
            Ok(handle) => {
                // SAFETY: `handle` came from a successful CreateFileW call and
                // is not used after this close.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                Ok(())
            }
            Err(error) => {
                if crate::windows_error_code(&error) == 5 {
                    Err(PlatformError::AccessDenied)
                } else {
                    Err(fallback.clone())
                }
            }
        }
    }

    fn remove_path(path: &Path) -> Result<(), PlatformError> {
        remove_path_with_fallback(path, &PlatformError::BackupIo)
    }

    #[allow(clippy::permissions_set_readonly_false)]
    fn remove_path_with_fallback(
        path: &Path,
        fallback: &PlatformError,
    ) -> Result<(), PlatformError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error_to_platform(&error, fallback)),
        };
        if is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        if metadata.is_dir() {
            let mut children = fs::read_dir(path)
                .map_err(|error| io_error_to_platform(&error, fallback))?
                .map(|entry| {
                    entry
                        .map(|entry| entry.path())
                        .map_err(|error| io_error_to_platform(&error, fallback))
                })
                .collect::<Result<Vec<_>, _>>()?;
            children.sort();
            for child in children {
                remove_path_with_fallback(&child, fallback)?;
            }
            let mut permissions = metadata.permissions();
            if permissions.readonly() {
                permissions.set_readonly(false);
                let _ = fs::set_permissions(path, permissions);
            }
            fs::remove_dir(path).map_err(|error| io_error_to_platform(&error, fallback))
        } else if metadata.is_file() {
            remove_file_force_with_fallback(path, fallback)
        } else {
            Err(PlatformError::BackupUnsafeTarget)
        }
    }

    fn remove_file_force(path: &Path) -> Result<(), PlatformError> {
        remove_file_force_with_fallback(path, &PlatformError::BackupIo)
    }

    #[allow(clippy::permissions_set_readonly_false)]
    fn remove_file_force_with_fallback(
        path: &Path,
        fallback: &PlatformError,
    ) -> Result<(), PlatformError> {
        let metadata =
            fs::symlink_metadata(path).map_err(|error| io_error_to_platform(&error, fallback))?;
        if !metadata.is_file() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupUnsafeTarget);
        }
        let mut permissions = metadata.permissions();
        if permissions.readonly() {
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions)
                .map_err(|error| io_error_to_platform(&error, fallback))?;
        }
        fs::remove_file(path).map_err(|error| io_error_to_platform(&error, fallback))
    }

    fn rollback_entries(staging: &Path, entries: &[BackupEntry], _limits: &BackupLimits) -> bool {
        let mut all_restored = true;
        for entry in entries.iter().rev() {
            let restored = match &entry.payload {
                BackupPayload::File { stored_path, .. }
                | BackupPayload::Directory { stored_path, .. } => {
                    restore_backup_stored_path(staging, stored_path, &entry.target)
                }
                BackupPayload::RegistryKey { metadata_path, .. } => {
                    restore_backup_registry_key(staging, metadata_path, &entry.target)
                }
                BackupPayload::RegistryValue { metadata_path, .. } => {
                    restore_backup_registry_value(staging, metadata_path, &entry.target)
                }
            };
            all_restored &= restored;
        }
        all_restored
    }

    fn restore_backup_stored_path(
        staging: &Path,
        stored_path: &str,
        target: &LeftoverTarget,
    ) -> bool {
        let LeftoverTarget::FileSystem(destination) = target else {
            return false;
        };
        let source = staging.join(stored_path.split('/').collect::<PathBuf>());
        if fs::symlink_metadata(destination).is_ok() {
            return false;
        }
        if let Some(parent) = destination.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        match fs::rename(&source, destination) {
            Ok(()) => true,
            Err(error) if error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {
                let Some(parent) = destination.parent() else {
                    return false;
                };
                if fs::create_dir_all(parent).is_err() {
                    return false;
                }
                let copied =
                    if fs::symlink_metadata(&source).is_ok_and(|metadata| metadata.is_dir()) {
                        copy_directory_tree(&source, destination, &BackupLimits::default(), None)
                            .is_ok()
                    } else {
                        copy_file_with_metadata(&source, destination, None).is_ok()
                    };
                copied && remove_path(&source).is_ok()
            }
            Err(_) => false,
        }
    }

    fn restore_backup_registry_key(
        staging: &Path,
        metadata_path: &str,
        target: &LeftoverTarget,
    ) -> bool {
        let LeftoverTarget::RegistryKey(key) = target else {
            return false;
        };
        let bytes = match read_limited_file(
            &staging.join(metadata_path.split('/').collect::<PathBuf>()),
            64 * 1024 * 1024,
            PlatformError::BackupCorrupt,
        ) {
            Ok(bytes) => bytes,
            Err(_) => return false,
        };
        let backup: RegistryKeyBackup = match serde_json::from_slice(&bytes) {
            Ok(backup) => backup,
            Err(_) => return false,
        };
        merge_registry_key_backup(&backup, &BackupLimits::default()).is_ok()
            && registry_key_exists(key).ok() == Some(true)
    }

    fn restore_backup_registry_value(
        staging: &Path,
        metadata_path: &str,
        target: &LeftoverTarget,
    ) -> bool {
        let LeftoverTarget::RegistryValue { key, .. } = target else {
            return false;
        };
        let bytes = match read_limited_file(
            &staging.join(metadata_path.split('/').collect::<PathBuf>()),
            64 * 1024 * 1024,
            PlatformError::BackupCorrupt,
        ) {
            Ok(bytes) => bytes,
            Err(_) => return false,
        };
        let backup: RegistryValueBackup = match serde_json::from_slice(&bytes) {
            Ok(backup) => backup,
            Err(_) => return false,
        };
        set_registry_value(key, &backup.value).is_ok()
    }

    fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| PlatformError::BackupIo)?;
        file.write_all(bytes).map_err(|_| PlatformError::BackupIo)?;
        file.sync_all().map_err(|_| PlatformError::BackupIo)
    }

    fn read_limited_file(
        path: &Path,
        limit: usize,
        too_big_error: PlatformError,
    ) -> Result<Vec<u8>, PlatformError> {
        let metadata = fs::symlink_metadata(path).map_err(|_| PlatformError::BackupCorrupt)?;
        if !metadata.is_file() || is_reparse_point(&metadata) {
            return Err(PlatformError::BackupCorrupt);
        }
        if metadata.len() > limit as u64 {
            return Err(too_big_error);
        }
        let mut file = File::open(path).map_err(|_| PlatformError::BackupCorrupt)?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.read_to_end(&mut bytes)
            .map_err(|_| PlatformError::BackupCorrupt)?;
        if bytes.len() > limit {
            return Err(too_big_error);
        }
        Ok(bytes)
    }

    #[allow(clippy::permissions_set_readonly_false)]
    fn set_modified_unix(path: &Path, seconds: u64) -> Result<(), PlatformError> {
        let time = UNIX_EPOCH
            .checked_add(Duration::from_secs(seconds))
            .ok_or(PlatformError::BackupCorrupt)?;
        let permissions = fs::metadata(path)
            .map_err(|_| PlatformError::BackupIo)?
            .permissions();
        let was_readonly = permissions.readonly();
        if was_readonly {
            let mut writable = permissions.clone();
            writable.set_readonly(false);
            fs::set_permissions(path, writable).map_err(|_| PlatformError::BackupIo)?;
        }
        let file = OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|_| PlatformError::BackupIo)?;
        file.set_times(FileTimes::new().set_modified(time))
            .map_err(|_| PlatformError::BackupIo)?;
        drop(file);
        if was_readonly {
            fs::set_permissions(path, permissions).map_err(|_| PlatformError::BackupIo)?;
        }
        Ok(())
    }

    fn ensure_no_reparse_ancestors(path: &Path, include_self: bool) -> Result<(), PlatformError> {
        let mut ancestors: Vec<&Path> = path.ancestors().collect();
        ancestors.reverse();
        let count = ancestors.len();
        for (index, ancestor) in ancestors.into_iter().enumerate() {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            if !include_self && index + 1 == count {
                continue;
            }
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) => {
                    if is_reparse_point(&metadata) {
                        return Err(PlatformError::BackupUnsafeTarget);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(PlatformError::BackupIo),
            }
        }
        Ok(())
    }

    fn is_reparse_point(metadata: &fs::Metadata) -> bool {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }

    fn modified_unix(metadata: &fs::Metadata) -> Option<u64> {
        metadata
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs())
    }

    fn unix_now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0)
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;

        path.as_os_str().encode_wide().chain([0]).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use tempfile::tempdir;
    use unis_core::{BackupManifest, BackupPayload, LeftoverTarget, SystemLocations};

    use super::*;

    fn locations() -> SystemLocations {
        SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            local_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local")),
            roaming_app_data: Some(PathBuf::from(r"C:\Users\Contoso\AppData\Roaming")),
            user_profile: Some(PathBuf::from(r"C:\Users\Contoso")),
            documents: Some(PathBuf::from(r"C:\Users\Contoso\Documents")),
            desktop: Some(PathBuf::from(r"C:\Users\Contoso\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Contoso\Downloads")),
            ..SystemLocations::default()
        }
    }

    fn store(root: &std::path::Path) -> WindowsBackupStore {
        WindowsBackupStore::with_locations(root.join("backups"), locations())
    }

    fn filesystem_target(path: &std::path::Path) -> LeftoverTarget {
        LeftoverTarget::FileSystem(path.to_path_buf())
    }

    fn completed(outcome: BackupRunOutcome) -> BackupManifest {
        match outcome {
            BackupRunOutcome::Completed {
                manifest,
                skipped_targets: 0,
            } => manifest,
            other => panic!("expected a completed backup without skips, got {other:?}"),
        }
    }

    #[test]
    fn resolves_sandbox_and_local_app_data_roots() {
        assert_eq!(
            backup_root_with(
                Some(OsStr::new(r"C:\Sandbox")),
                Some(OsStr::new(r"C:\Users\Contoso\AppData\Local"))
            ),
            Some(PathBuf::from(r"C:\Sandbox\backups"))
        );
        assert_eq!(
            backup_root_with(None, Some(OsStr::new(r"C:\Users\Contoso\AppData\Local"))),
            Some(PathBuf::from(
                r"C:\Users\Contoso\AppData\Local\unis\backups"
            ))
        );
        assert_eq!(backup_root_with(None, None), None);
    }

    #[cfg(windows)]
    #[test]
    fn backs_up_restores_overwrites_and_deletes_a_file() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("work").join("Contoso.txt");
        fs::create_dir_all(target.parent().expect("parent")).expect("work dir");
        fs::write(&target, b"original-contoso-data").expect("fixture");
        let original_modified = fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("modified");

        let mut request = BackupRequest::new(vec![filesystem_target(&target)]);
        request.app_id = Some("registry:hkcu:64:Contoso".to_string());
        request.app_name = Some("Contoso Editor".to_string());
        let manifest = completed(store.backup(&request).expect("backup"));

        assert!(!target.exists());
        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.app_name.as_deref(), Some("Contoso Editor"));
        assert_eq!(manifest.entries.len(), 1);
        let BackupPayload::File {
            size_bytes,
            sha256,
            stored_path,
            ..
        } = &manifest.entries[0].payload
        else {
            panic!("expected file payload");
        };
        assert_eq!(*size_bytes, b"original-contoso-data".len() as u64);
        assert_eq!(*sha256, unis_core::sha256_hex(b"original-contoso-data"));
        assert!(store.root().join(&manifest.id).join(stored_path).is_file());

        let summaries = store.list_backups().expect("list");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, manifest.id);
        assert_eq!(summaries[0].entry_count, 1);
        assert_eq!(summaries[0].total_size_bytes, *size_bytes);

        let plan = store.prepare_restore(&manifest.id).expect("prepare");
        assert!(!plan.has_conflicts());
        assert_eq!(plan.conflict_count(), 0);
        let report = store.restore(&manifest.id, false).expect("restore");
        assert_eq!(report.restored_count, 1);
        assert_eq!(report.overwritten_count, 0);
        assert_eq!(fs::read(&target).expect("read"), b"original-contoso-data");
        let restored_modified = fs::metadata(&target)
            .expect("metadata")
            .modified()
            .expect("time");
        let original_seconds = original_modified
            .duration_since(std::time::UNIX_EPOCH)
            .expect("unix time")
            .as_secs();
        let restored_seconds = restored_modified
            .duration_since(std::time::UNIX_EPOCH)
            .expect("unix time")
            .as_secs();
        assert_eq!(restored_seconds, original_seconds);

        fs::write(&target, b"replacement").expect("conflict fixture");
        let plan = store.prepare_restore(&manifest.id).expect("conflict plan");
        assert!(plan.has_conflicts());
        assert_eq!(plan.conflict_count(), 1);
        assert!(matches!(
            store.restore(&manifest.id, false),
            Err(PlatformError::BackupTargetExists)
        ));
        assert_eq!(fs::read(&target).expect("read"), b"replacement");

        let report = store
            .restore(&manifest.id, true)
            .expect("overwrite restore");
        assert_eq!(report.overwritten_count, 1);
        assert_eq!(fs::read(&target).expect("read"), b"original-contoso-data");

        store.delete_backup(&manifest.id).expect("delete backup");
        assert!(store.list_backups().expect("list empty").is_empty());
        assert!(matches!(
            store.delete_backup(&manifest.id),
            Err(PlatformError::BackupNotFound)
        ));
        assert!(matches!(
            store.delete_backup("../escape"),
            Err(PlatformError::BackupInvalidRequest)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn restores_only_the_selected_targets_from_a_backup() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let work = dir.path().join("work");
        let first = work.join("Contoso.txt");
        let second = work.join("Contoso.log");
        fs::create_dir_all(&work).expect("work dir");
        fs::write(&first, b"first-contoso-data").expect("fixture first");
        fs::write(&second, b"second-contoso-data").expect("fixture second");

        let manifest = completed(
            store
                .backup(&BackupRequest::new(vec![
                    filesystem_target(&first),
                    filesystem_target(&second),
                ]))
                .expect("backup"),
        );
        assert_eq!(manifest.entries.len(), 2);
        assert!(!first.exists());
        assert!(!second.exists());

        let report = store
            .restore_selected(&manifest.id, &[filesystem_target(&first)], false)
            .expect("restore selected");
        assert_eq!(report.backup_id, manifest.id);
        assert_eq!(report.restored_count, 1);
        assert_eq!(report.overwritten_count, 0);
        assert_eq!(
            fs::read(&first).expect("first restored"),
            b"first-contoso-data"
        );
        assert!(!second.exists());

        fs::write(&first, b"replacement").expect("conflict fixture");
        assert!(matches!(
            store.restore_selected(&manifest.id, &[filesystem_target(&first)], false),
            Err(PlatformError::BackupTargetExists)
        ));
        let report = store
            .restore_selected(
                &manifest.id,
                &[filesystem_target(&first), filesystem_target(&second)],
                true,
            )
            .expect("overwrite selected");
        assert_eq!(report.restored_count, 2);
        assert_eq!(report.overwritten_count, 1);
        assert_eq!(
            fs::read(&first).expect("first restored"),
            b"first-contoso-data"
        );
        assert_eq!(
            fs::read(&second).expect("second restored"),
            b"second-contoso-data"
        );
    }

    #[cfg(windows)]
    #[test]
    fn selected_restore_rejects_empty_unknown_and_duplicate_targets() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let work = dir.path().join("work");
        let target = work.join("Contoso.txt");
        fs::create_dir_all(&work).expect("work dir");
        fs::write(&target, b"contoso-data").expect("fixture");
        let manifest = completed(
            store
                .backup(&BackupRequest::new(vec![filesystem_target(&target)]))
                .expect("backup"),
        );

        assert!(matches!(
            store.restore_selected(&manifest.id, &[], false),
            Err(PlatformError::BackupInvalidRequest)
        ));
        assert!(matches!(
            store.restore_selected(
                &manifest.id,
                &[filesystem_target(&work.join("Other.txt"))],
                false
            ),
            Err(PlatformError::BackupInvalidRequest)
        ));
        assert!(matches!(
            store.restore_selected(
                &manifest.id,
                &[filesystem_target(&target), filesystem_target(&target)],
                false
            ),
            Err(PlatformError::BackupInvalidRequest)
        ));
        assert!(!target.exists());
    }

    #[cfg(windows)]
    #[test]
    fn round_trips_directories_with_empty_folders_and_readonly_files() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso");
        fs::create_dir_all(target.join("bin")).expect("bin");
        fs::create_dir_all(target.join("data").join("empty")).expect("empty");
        fs::write(target.join("bin").join("app.exe"), b"binary").expect("exe");
        let config = target.join("data").join("config.ini");
        fs::write(&config, b"mode=test").expect("config");
        let mut permissions = fs::metadata(&config).expect("metadata").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&config, permissions).expect("readonly");

        let manifest = completed(
            store
                .backup(&BackupRequest::new(vec![filesystem_target(&target)]))
                .expect("backup directory"),
        );
        assert!(!target.exists());
        let BackupPayload::Directory {
            size_bytes,
            file_count,
            directory_count,
            sha256,
            ..
        } = &manifest.entries[0].payload
        else {
            panic!("expected directory payload");
        };
        assert_eq!(*size_bytes, 15);
        assert_eq!(*file_count, 2);
        assert_eq!(*directory_count, 3);
        assert_eq!(sha256.len(), 64);

        let plan = store.prepare_restore(&manifest.id).expect("prepare");
        assert!(!plan.has_conflicts());
        let report = store.restore(&manifest.id, false).expect("restore");
        assert_eq!(report.restored_count, 1);
        assert_eq!(
            fs::read(target.join("bin").join("app.exe")).expect("exe"),
            b"binary"
        );
        assert_eq!(fs::read(&config).expect("config"), b"mode=test");
        assert!(target.join("data").join("empty").is_dir());
        assert!(
            fs::metadata(&config)
                .expect("metadata")
                .permissions()
                .readonly()
        );
    }

    #[cfg(windows)]
    #[test]
    fn skips_targets_that_disappeared_before_capture() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let work = dir.path().join("work");
        fs::create_dir_all(&work).expect("work dir");
        let vanished = work.join("vanished.txt");
        let existing = work.join("existing.txt");
        fs::write(&existing, b"still-here").expect("fixture");

        let outcome = store
            .backup(&BackupRequest::new(vec![
                filesystem_target(&vanished),
                filesystem_target(&existing),
            ]))
            .expect("backup with a vanished target");

        let BackupRunOutcome::Completed {
            manifest,
            skipped_targets,
        } = outcome
        else {
            panic!("expected a completed backup");
        };
        assert_eq!(skipped_targets, 1);
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0].target, filesystem_target(&existing));
        assert!(!existing.exists());
        let plan = store.prepare_restore(&manifest.id).expect("prepare");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].target, filesystem_target(&existing));
    }

    #[cfg(windows)]
    #[test]
    fn reports_nothing_to_do_when_every_target_is_gone() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let vanished = dir.path().join("work").join("vanished.txt");

        let outcome = store
            .backup(&BackupRequest::new(vec![filesystem_target(&vanished)]))
            .expect("backup with every target gone");

        assert_eq!(outcome, BackupRunOutcome::NothingToDo);
        assert!(store.list_backups().expect("list").is_empty());
        assert_eq!(fs::read_dir(store.root()).expect("root").count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn permanently_deletes_targets_without_creating_a_backup() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso");
        fs::create_dir_all(target.join("nested")).expect("dir");
        let readonly = target.join("nested").join("readonly.txt");
        fs::write(&readonly, b"permanent").expect("file");
        let mut permissions = fs::metadata(&readonly).expect("metadata").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&readonly, permissions).expect("readonly");
        let missing = dir.path().join("Missing");

        let outcome = store
            .delete_targets(&[filesystem_target(&target), filesystem_target(&missing)])
            .expect("permanent delete");

        assert_eq!(
            outcome,
            DirectDeleteOutcome::Completed {
                deleted_targets: 1,
                skipped_targets: 1,
            }
        );
        assert!(!target.exists());
        assert!(store.list_backups().expect("list").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn permanent_delete_reports_nothing_to_do_when_all_targets_are_gone() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let missing = dir.path().join("Missing");

        let outcome = store
            .delete_targets(&[filesystem_target(&missing)])
            .expect("missing target");

        assert_eq!(outcome, DirectDeleteOutcome::NothingToDo);
        assert!(store.list_backups().expect("list").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn permanent_delete_rejects_nested_junctions_before_deleting_anything() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso");
        let outside = dir.path().join("Outside");
        fs::create_dir_all(&target).expect("target dir");
        fs::create_dir_all(&outside).expect("outside dir");
        fs::write(target.join("keep.txt"), b"keep").expect("target file");
        fs::write(outside.join("secret.txt"), b"secret").expect("outside file");
        let link = target.join("linked");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run mklink");
        if !status.success() {
            return;
        }

        let result = store.delete_targets(&[filesystem_target(&target)]);

        assert!(matches!(result, Err(PlatformError::BackupUnsafeTarget)));
        assert!(target.join("keep.txt").is_file());
        assert!(outside.join("secret.txt").is_file());
    }

    #[cfg(windows)]
    #[test]
    fn permanent_delete_cancels_between_targets_without_rollback_claims() {
        struct CancelAfterFirst {
            progress: Vec<DirectDeleteProgress>,
        }

        impl DirectDeleteObserver for CancelAfterFirst {
            fn progress(&mut self, progress: DirectDeleteProgress) {
                self.progress.push(progress);
            }

            fn should_cancel(&self) -> bool {
                self.progress
                    .iter()
                    .any(|progress| progress.completed_targets >= 1)
            }
        }

        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, b"first").expect("first");
        fs::write(&second, b"second").expect("second");
        let mut observer = CancelAfterFirst {
            progress: Vec::new(),
        };

        let outcome = store
            .delete_targets_with_observer(
                &[filesystem_target(&first), filesystem_target(&second)],
                &mut observer,
            )
            .expect("cancelled permanent delete");

        assert_eq!(
            outcome,
            DirectDeleteOutcome::Cancelled {
                completed_targets: 1,
                total_targets: 2,
            }
        );
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[cfg(windows)]
    #[test]
    fn copy_fallback_verifies_before_removing_the_source() {
        let dir = tempdir().expect("temp dir");
        let mut store = store(dir.path());
        store.force_copy = true;
        let target = dir.path().join("Contoso");
        fs::create_dir_all(target.join("nested")).expect("nested");
        fs::write(target.join("nested").join("data.bin"), b"copy-fallback").expect("file");
        let readonly = target.join("nested").join("readonly.txt");
        fs::write(&readonly, b"read only").expect("readonly fixture");
        let mut permissions = fs::metadata(&readonly).expect("metadata").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&readonly, permissions).expect("readonly");

        let manifest = completed(
            store
                .backup(&BackupRequest::new(vec![filesystem_target(&target)]))
                .expect("copy backup"),
        );
        assert!(!target.exists());
        let report = store.restore(&manifest.id, false).expect("restore");
        assert_eq!(report.restored_count, 1);
        assert_eq!(
            fs::read(target.join("nested").join("data.bin")).expect("data"),
            b"copy-fallback"
        );
        assert_eq!(fs::read(&readonly).expect("readonly"), b"read only");
    }

    #[cfg(windows)]
    #[test]
    fn copy_fallback_does_not_delete_a_locked_source() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let dir = tempdir().expect("temp dir");
        let mut store = store(dir.path());
        store.force_copy = true;
        let target = dir.path().join("Contoso");
        fs::create_dir_all(&target).expect("dir");
        let locked = target.join("locked.bin");
        fs::write(&locked, b"keep-me").expect("file");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .open(&locked)
            .expect("lock file");

        let result = store.backup(&BackupRequest::new(vec![filesystem_target(&target)]));
        assert!(matches!(result, Err(PlatformError::BackupIo)));
        assert_eq!(fs::read(&locked).expect("source remains"), b"keep-me");
        assert!(store.list_backups().expect("list").is_empty());
        let leftovers: Vec<_> = fs::read_dir(store.root())
            .expect("root")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().starts_with(".staging-"))
            .collect();
        assert!(leftovers.is_empty());
        drop(held);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_protected_roots_ancestors_and_reparse_points() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso");
        let outside = dir.path().join("Outside");
        fs::create_dir_all(&target).expect("target");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(target.join("app.dat"), b"app").expect("app");
        fs::write(outside.join("secret.txt"), b"secret").expect("secret");

        assert!(matches!(
            store.backup(&BackupRequest::new(vec![filesystem_target(
                &PathBuf::from(r"C:\Windows\System32\Contoso")
            )])),
            Err(PlatformError::BackupUnsafeTarget)
        ));
        assert!(matches!(
            store.backup(&BackupRequest::new(vec![filesystem_target(dir.path())])),
            Err(PlatformError::BackupUnsafeTarget)
        ));
        assert!(dir.path().join("backups").exists());

        let link = target.join("linked");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run mklink");
        if status.success() {
            assert!(matches!(
                store.backup(&BackupRequest::new(vec![filesystem_target(&target)])),
                Err(PlatformError::BackupUnsafeTarget)
            ));
            assert!(target.join("app.dat").is_file());
            assert_eq!(
                fs::read(outside.join("secret.txt")).expect("secret"),
                b"secret"
            );
            assert!(matches!(
                store.backup(&BackupRequest::new(vec![filesystem_target(&link)])),
                Err(PlatformError::BackupUnsafeTarget)
            ));
        }
    }

    #[cfg(windows)]
    #[test]
    fn detects_corrupt_payloads_and_invalid_manifest_paths() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso.txt");
        fs::write(&target, b"payload").expect("fixture");
        let manifest = completed(
            store
                .backup(&BackupRequest::new(vec![filesystem_target(&target)]))
                .expect("backup"),
        );
        let BackupPayload::File { stored_path, .. } = &manifest.entries[0].payload else {
            panic!("file payload");
        };
        let payload_path = store.root().join(&manifest.id).join(stored_path);
        fs::write(&payload_path, b"tampered").expect("tamper payload");

        assert!(matches!(
            store.prepare_restore(&manifest.id),
            Err(PlatformError::BackupCorrupt)
        ));
        assert!(matches!(
            store.restore(&manifest.id, false),
            Err(PlatformError::BackupCorrupt)
        ));
        assert!(!target.exists());

        let manifest_path = store.root().join(&manifest.id).join("manifest.json");
        let mut parsed: BackupManifest =
            serde_json::from_slice(&fs::read(&manifest_path).expect("manifest bytes"))
                .expect("parse manifest");
        if let BackupPayload::File { stored_path, .. } = &mut parsed.entries[0].payload {
            *stored_path = "../outside".to_string();
        }
        fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&parsed).expect("encode manifest"),
        )
        .expect("tamper manifest");
        assert!(matches!(
            store.load_manifest(&manifest.id),
            Err(PlatformError::BackupInvalidManifest)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn enforces_limits_before_moving_any_source() {
        let dir = tempdir().expect("temp dir");
        let store = store(dir.path()).with_limits(BackupLimits {
            max_entries: 1,
            ..BackupLimits::default()
        });
        let target = dir.path().join("Contoso");
        fs::create_dir_all(&target).expect("dir");
        fs::write(target.join("one.txt"), b"1").expect("one");
        fs::write(target.join("two.txt"), b"2").expect("two");

        assert!(matches!(
            store.backup(&BackupRequest::new(vec![filesystem_target(&target)])),
            Err(PlatformError::BackupTooLarge)
        ));
        assert!(target.join("one.txt").is_file());
        assert!(target.join("two.txt").is_file());
        assert!(store.list_backups().expect("list").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn backup_cancellation_rolls_back_completed_targets_and_reports_progress() {
        struct CancelAfterFirstTarget {
            progress: Vec<BackupProgress>,
        }

        impl BackupObserver for CancelAfterFirstTarget {
            fn progress(&mut self, progress: BackupProgress) {
                self.progress.push(progress);
            }

            fn should_cancel(&self) -> bool {
                self.progress.iter().any(|progress| {
                    progress.phase == BackupPhase::Capturing && progress.completed_targets >= 1
                })
            }
        }

        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let work = dir.path().join("work");
        fs::create_dir_all(&work).expect("work dir");
        let first = work.join("first.txt");
        let second = work.join("second.txt");
        fs::write(&first, b"first").expect("first");
        fs::write(&second, b"second").expect("second");
        let request =
            BackupRequest::new(vec![filesystem_target(&first), filesystem_target(&second)]);
        let mut observer = CancelAfterFirstTarget {
            progress: Vec::new(),
        };

        let outcome = store
            .backup_with_observer(&request, &mut observer)
            .expect("cancelled backup");

        assert_eq!(
            outcome,
            BackupRunOutcome::Cancelled(BackupCancellation {
                phase: BackupPhase::Capturing,
                completed_targets: 1,
                total_targets: 2,
                rolled_back: true,
            })
        );
        assert_eq!(fs::read(&first).expect("first restored"), b"first");
        assert_eq!(fs::read(&second).expect("second untouched"), b"second");
        assert!(store.list_backups().expect("list").is_empty());
        assert_eq!(
            fs::read_dir(store.root()).expect("root").count(),
            0,
            "cancelled staging or backup directories must not remain"
        );
        assert_eq!(
            observer.progress[0],
            BackupProgress {
                phase: BackupPhase::Capturing,
                completed_targets: 0,
                total_targets: 2,
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn backup_cancels_during_single_target_work_without_moving_source() {
        use std::cell::Cell;

        struct CancelOnFifthPoll(Cell<usize>);

        impl BackupObserver for CancelOnFifthPoll {
            fn should_cancel(&self) -> bool {
                let calls = self.0.get() + 1;
                self.0.set(calls);
                calls >= 5
            }
        }

        let dir = tempdir().expect("temp dir");
        let store = store(dir.path());
        let target = dir.path().join("Contoso").join("large.bin");
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(&target, vec![7u8; 256 * 1024]).expect("fixture");
        let request = BackupRequest::new(vec![filesystem_target(&target)]);
        let mut observer = CancelOnFifthPoll(Cell::new(0));

        let outcome = store
            .backup_with_observer(&request, &mut observer)
            .expect("cancelled backup");

        assert_eq!(
            outcome,
            BackupRunOutcome::Cancelled(BackupCancellation {
                phase: BackupPhase::Capturing,
                completed_targets: 0,
                total_targets: 1,
                rolled_back: true,
            })
        );
        assert_eq!(fs::read(&target).expect("source intact").len(), 256 * 1024);
        assert!(store.list_backups().expect("list").is_empty());
        assert_eq!(fs::read_dir(store.root()).expect("root").count(), 0);
    }

    #[cfg(windows)]
    mod windows_tests {
        use tempfile::tempdir;
        use unis_core::{LeftoverTarget, RegistryHive, RegistryKeyRef, RegistryView};
        use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD,
            REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW,
            RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        };
        use windows::core::PCWSTR;

        use super::*;

        const KEY_DELETE: REG_SAM_FLAGS = REG_SAM_FLAGS(0x0001_0000);

        fn wide(value: &str) -> Vec<u16> {
            value.encode_utf16().chain([0]).collect()
        }

        fn create_key(path: &str) -> HKEY {
            let path = wide(path);
            let mut handle = HKEY::default();
            // SAFETY: the path is NUL-terminated and `handle` is a valid out
            // pointer for the duration of the call.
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
            let data: Vec<u16> = value.encode_utf16().chain([0]).collect();
            let bytes: Vec<u8> = data.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            // SAFETY: the value name is NUL-terminated and the byte slice lives
            // until the call returns.
            let code = unsafe {
                RegSetValueExW(handle, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes))
            };
            assert_eq!(code, ERROR_SUCCESS);
        }

        fn query_dword(handle: HKEY, name: &str) -> Option<u32> {
            let name = wide(name);
            let mut value_type = REG_VALUE_TYPE(0);
            let mut data = [0u8; 4];
            let mut size = data.len() as u32;
            // SAFETY: the value name is NUL-terminated, `data` has four writable
            // bytes, and `size` is a valid output pointer.
            let code = unsafe {
                RegQueryValueExW(
                    handle,
                    PCWSTR(name.as_ptr()),
                    None,
                    Some(&raw mut value_type),
                    Some(data.as_mut_ptr()),
                    Some(&raw mut size),
                )
            };
            (code == ERROR_SUCCESS && value_type == REG_DWORD && size == 4)
                .then(|| u32::from_le_bytes(data))
        }

        fn key_exists(path: &str) -> bool {
            let path = wide(path);
            let mut handle = HKEY::default();
            // SAFETY: the path is NUL-terminated and `handle` is a valid out
            // pointer for the duration of the call.
            let code = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    None,
                    KEY_READ | KEY_WOW64_64KEY,
                    &raw mut handle,
                )
            };
            if code == ERROR_SUCCESS {
                // SAFETY: `handle` came from a successful open and is closed once.
                unsafe {
                    let _ = RegCloseKey(handle);
                }
                true
            } else {
                assert!(code == ERROR_FILE_NOT_FOUND || code.0 == 2);
                false
            }
        }

        fn delete_key(path: &str) {
            let (parent, leaf) = path.rsplit_once('\\').expect("parent path");
            let parent = wide(parent);
            let leaf = wide(leaf);
            let mut handle = HKEY::default();
            // SAFETY: the path is NUL-terminated and `handle` is a valid out
            // pointer for the duration of the call.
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
                // SAFETY: `handle` is open for delete access and `leaf` is a
                // NUL-terminated subkey name.
                let _ = unsafe { RegDeleteTreeW(handle, PCWSTR(leaf.as_ptr())) };
                // SAFETY: `handle` is open in the 64-bit view and `leaf` is a
                // NUL-terminated child key name.
                let _ = unsafe {
                    RegDeleteKeyExW(handle, PCWSTR(leaf.as_ptr()), KEY_WOW64_64KEY.0, None)
                };
                // SAFETY: `handle` came from a successful open and is closed once.
                unsafe {
                    let _ = RegCloseKey(handle);
                }
            }
        }

        #[test]
        #[ignore = "writes the real Windows registry; run only with UNIS_DISPOSABLE_MACHINE=1"]
        fn backs_up_and_restores_a_real_registry_key() {
            let root_path = format!(
                r"Software\Contoso\unis-backup-parent-{}",
                std::process::id()
            );
            let path = format!(r"{root_path}\target");
            delete_key(&root_path);
            delete_key(&path);
            let root = create_key(&path);
            set_sz(root, "", "Contoso");
            let count_name = wide("Count");
            let count = 42u32.to_le_bytes();
            // SAFETY: the key handle is writable, the name is NUL-terminated,
            // and the four-byte data slice lives for the call.
            let code = unsafe {
                RegSetValueExW(
                    root,
                    PCWSTR(count_name.as_ptr()),
                    None,
                    REG_DWORD,
                    Some(&count),
                )
            };
            assert_eq!(code, ERROR_SUCCESS);
            let subpath = format!(r"{path}\Settings");
            let child = create_key(&subpath);
            set_sz(child, "Mode", "test");
            // SAFETY: `child` came from a successful create and is closed once.
            unsafe {
                let _ = RegCloseKey(child);
            }
            // SAFETY: `root` came from a successful create and is closed once.
            unsafe {
                let _ = RegCloseKey(root);
            }

            let dir = tempdir().expect("temp dir");
            let store = store(dir.path());
            let key = RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                path.clone(),
            );
            let manifest = completed(
                store
                    .backup(&BackupRequest::new(vec![LeftoverTarget::RegistryKey(
                        key.clone(),
                    )]))
                    .expect("backup registry key"),
            );
            assert!(!key_exists(&path));
            let plan = store.prepare_restore(&manifest.id).expect("prepare");
            assert!(!plan.has_conflicts());
            store
                .restore(&manifest.id, false)
                .expect("restore registry key");
            assert!(key_exists(&path));
            let restored = create_key(&path);
            assert_eq!(query_dword(restored, "Count"), Some(42));
            let child_wide = wide("Settings");
            let mut child = HKEY::default();
            // SAFETY: the subkey name is NUL-terminated, `restored` is an open
            // key, and `child` is a valid out pointer.
            let code = unsafe {
                RegOpenKeyExW(
                    restored,
                    PCWSTR(child_wide.as_ptr()),
                    None,
                    KEY_READ | KEY_WOW64_64KEY,
                    &raw mut child,
                )
            };
            assert_eq!(code, ERROR_SUCCESS);
            // SAFETY: `child` came from a successful open and is closed once.
            unsafe {
                let _ = RegCloseKey(child);
            }
            // SAFETY: `restored` came from a successful create and is closed once.
            unsafe {
                let _ = RegCloseKey(restored);
            }
            delete_key(&path);
            delete_key(&root_path);
        }

        #[test]
        #[ignore = "reads the real Windows registry; run only with UNIS_DISPOSABLE_MACHINE=1"]
        fn treats_missing_registry_keys_and_values_as_nothing_to_do() {
            let dir = tempdir().expect("temp dir");
            let store = store(dir.path());
            let key = RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                format!(r"Software\Contoso\unis-missing-{}", std::process::id()),
            );

            let missing_key = store
                .backup(&BackupRequest::new(vec![LeftoverTarget::RegistryKey(
                    key.clone(),
                )]))
                .expect("missing registry key");
            assert_eq!(missing_key, BackupRunOutcome::NothingToDo);

            let missing_value = store
                .backup(&BackupRequest::new(vec![LeftoverTarget::RegistryValue {
                    key,
                    name: "Missing".to_string(),
                }]))
                .expect("missing registry value");
            assert_eq!(missing_value, BackupRunOutcome::NothingToDo);
            assert!(store.list_backups().expect("list").is_empty());
        }

        #[test]
        #[ignore = "writes the real Windows registry; run only with UNIS_DISPOSABLE_MACHINE=1"]
        fn permanently_deletes_a_real_registry_key() {
            // Each ignored test uses its own parent key so concurrent test
            // threads never delete sibling keys under a shared parent.
            let root_path = format!(
                r"Software\Contoso\unis-direct-parent-{}",
                std::process::id()
            );
            let path = format!(r"{root_path}\target");
            delete_key(&root_path);
            delete_key(&path);
            let root = create_key(&path);
            set_sz(root, "Mode", "permanent");
            // SAFETY: `root` came from a successful create and is closed once.
            unsafe {
                let _ = RegCloseKey(root);
            }

            let dir = tempdir().expect("temp dir");
            let store = store(dir.path());
            let key = RegistryKeyRef::new(
                RegistryHive::CurrentUser,
                RegistryView::Registry64,
                path.clone(),
            );
            let outcome = store
                .delete_targets(&[LeftoverTarget::RegistryKey(key)])
                .expect("permanent registry delete");

            assert_eq!(
                outcome,
                DirectDeleteOutcome::Completed {
                    deleted_targets: 1,
                    skipped_targets: 0,
                }
            );
            assert!(!key_exists(&path));
            assert!(store.list_backups().expect("list").is_empty());
            delete_key(&path);
            delete_key(&root_path);
        }
    }
}
