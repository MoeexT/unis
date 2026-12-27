//! Persistent local operation history stored beside quarantine backups.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use unis_core::OperationHistory;

use crate::PlatformError;

const MAX_HISTORY_BYTES: u64 = 1024 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Read and persist the local operation timeline.
pub trait HistoryStore: Send + Sync {
    fn load(&self) -> Result<OperationHistory, PlatformError>;
    fn save(&self, history: &OperationHistory) -> Result<(), PlatformError>;
}

/// Return `%LOCALAPPDATA%\unis\history.json`, or the sandboxed history file.
pub fn default_history_path() -> Option<PathBuf> {
    history_path_with(
        std::env::var_os("UNIS_SANDBOX_ROOT").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
    )
}

/// Pure path-resolution helper used by production code and tests.
pub fn history_path_with(
    sandbox_root: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(root) = sandbox_root.filter(|value| !value.is_empty()) {
        return Some(Path::new(root).join("history.json"));
    }
    local_app_data
        .filter(|value| !value.is_empty())
        .map(|base| Path::new(base).join("unis").join("history.json"))
}

/// File-backed history store with tolerant reads and atomic replacement.
#[derive(Debug, Clone)]
pub struct FileHistoryStore {
    path: PathBuf,
}

impl FileHistoryStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn standard() -> Result<Self, PlatformError> {
        default_history_path()
            .map(Self::new)
            .ok_or(PlatformError::HistoryUnavailable)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl HistoryStore for FileHistoryStore {
    fn load(&self) -> Result<OperationHistory, PlatformError> {
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(OperationHistory::default());
            }
            Err(_) => return Err(PlatformError::HistoryIo),
        };
        if !metadata.is_file() || is_reparse_point(&metadata) || metadata.len() > MAX_HISTORY_BYTES
        {
            return Ok(OperationHistory::default());
        }
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(OperationHistory::default());
            }
            Err(_) => return Err(PlatformError::HistoryIo),
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_HISTORY_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return Err(PlatformError::HistoryIo);
        }
        if bytes.len() as u64 > MAX_HISTORY_BYTES {
            return Ok(OperationHistory::default());
        }
        let Ok(raw_value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return Ok(OperationHistory::default());
        };
        let migrated = unis_core::migrate_history_json(raw_value);
        Ok(serde_json::from_value::<OperationHistory>(migrated.value)
            .map(OperationHistory::normalized)
            .unwrap_or_default())
    }

    fn save(&self, history: &OperationHistory) -> Result<(), PlatformError> {
        let bytes = serde_json::to_vec_pretty(&history.clone().normalized())
            .map_err(|_| PlatformError::HistoryIo)?;
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or(PlatformError::HistoryUnavailable)?;
        fs::create_dir_all(parent).map_err(|_| PlatformError::HistoryIo)?;
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                if !metadata.is_file() || is_reparse_point(&metadata) {
                    return Err(PlatformError::HistoryIo);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(PlatformError::HistoryIo),
        }
        let file_name = self
            .path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or(PlatformError::HistoryUnavailable)?;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(
            ".{file_name}.{}.{sequence}.tmp",
            std::process::id()
        ));
        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(&bytes)?;
            file.write_all(b"\n")?;
            file.sync_all()
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::HistoryIo);
        }
        if fs::rename(&temp, &self.path).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::HistoryIo);
        }
        Ok(())
    }
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use unis_core::HistoryKind;

    use super::*;

    #[test]
    fn resolves_sandbox_and_standard_paths() {
        assert_eq!(
            history_path_with(Some(OsStr::new(r"C:\Sandbox")), None),
            Some(Path::new(r"C:\Sandbox").join("history.json"))
        );
        assert_eq!(
            history_path_with(None, Some(OsStr::new(r"C:\Users\Contoso\AppData\Local"))),
            Some(
                Path::new(r"C:\Users\Contoso\AppData\Local")
                    .join("unis")
                    .join("history.json")
            )
        );
        assert_eq!(history_path_with(Some(OsStr::new("")), None), None);
        assert_eq!(history_path_with(None, None), None);
    }

    #[test]
    fn saves_and_loads_a_normalized_timeline() {
        let directory = tempfile::tempdir().expect("tempdir");
        let store = FileHistoryStore::new(directory.path().join("unis").join("history.json"));
        assert_eq!(
            store.load().expect("load empty"),
            OperationHistory::default()
        );

        let mut history = OperationHistory::default();
        history.push(
            1_700_000_000,
            HistoryKind::Restore {
                backup_id: "1700000000-contoso".to_string(),
                restored_targets: 2,
                overwritten_targets: 1,
                selected: true,
            },
        );
        store.save(&history).expect("save");
        let loaded = store.load().expect("load");
        assert_eq!(loaded, history);
    }

    #[test]
    fn treats_corrupt_or_missing_files_as_empty() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("history.json");
        fs::write(&path, b"{ not json").expect("write");
        let store = FileHistoryStore::new(&path);
        assert_eq!(
            store.load().expect("load corrupt"),
            OperationHistory::default()
        );

        fs::remove_file(&path).expect("remove");
        assert_eq!(
            store.load().expect("load missing"),
            OperationHistory::default()
        );
    }

    #[test]
    fn migrates_legacy_array_history_schema_on_load() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("history.json");
        fs::write(&path, b"[]").expect("legacy array");
        let store = FileHistoryStore::new(&path);
        let loaded = store.load().expect("migrated history");
        assert_eq!(loaded.version, unis_core::HISTORY_VERSION);
        assert!(loaded.entries.is_empty());
    }
}
