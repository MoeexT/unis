//! Enumerates top-level folders under allow-listed leftover locations.

use std::path::Path;

use crate::PlatformError;

/// Lists candidate folder names under locations chosen by the application layer.
pub trait LeftoverLocationDiscovery {
    fn child_directories(&self, root: &Path) -> Result<Vec<String>, PlatformError>;
}

/// Filesystem-backed folder discovery used by global leftover scans.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsLeftoverLocationDiscovery;

impl WindowsLeftoverLocationDiscovery {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
impl LeftoverLocationDiscovery for WindowsLeftoverLocationDiscovery {
    fn child_directories(&self, root: &Path) -> Result<Vec<String>, PlatformError> {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(PlatformError::LeftoverDiscoveryIo),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| PlatformError::LeftoverDiscoveryIo)?;
            let file_type = entry
                .file_type()
                .map_err(|_| PlatformError::LeftoverDiscoveryIo)?;
            if !file_type.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            names.push(name);
        }
        names.sort_by_cached_key(|name| name.to_lowercase());
        Ok(names)
    }
}

#[cfg(not(windows))]
impl LeftoverLocationDiscovery for WindowsLeftoverLocationDiscovery {
    fn child_directories(&self, _root: &Path) -> Result<Vec<String>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn lists_only_child_directories_sorted_by_name() {
        let temp = tempdir().expect("temp dir");
        fs::create_dir(temp.path().join("beta")).expect("create beta");
        fs::create_dir(temp.path().join("Alpha")).expect("create Alpha");
        fs::write(temp.path().join("notes.txt"), b"content").expect("create file");
        let discovery = WindowsLeftoverLocationDiscovery::new();

        let names = discovery.child_directories(temp.path()).expect("list");
        assert_eq!(names, vec!["Alpha".to_string(), "beta".to_string()]);
        assert!(
            discovery
                .child_directories(&temp.path().join("missing"))
                .expect("missing root")
                .is_empty()
        );
    }
}
