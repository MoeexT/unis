//! Bounded discovery of top-level portable applications inside user-registered directories.
//!
//! Strictly protects every registered container root so the parent tools directory can never
//! be targeted or removed as a single application.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use unis_core::{PortableAppEntry, is_protected_portable_container, is_safe_portable_child_target};

use crate::{SizeLimits, calculate_directory_size};

const MAX_PORTABLE_APPS_PER_ROOT: usize = 256;

/// Scan each registered portable root for top-level child app folders containing executables.
pub fn discover_portable_apps(registered_roots: &[String]) -> Vec<PortableAppEntry> {
    let mut results = Vec::new();
    let cancel = AtomicBool::new(false);

    for root_str in registered_roots {
        let root_path = Path::new(root_str);
        if !root_path.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(root_path) else {
            continue;
        };
        for entry in entries.flatten().take(MAX_PORTABLE_APPS_PER_ROOT) {
            let child_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&child_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let child_str = child_path.display().to_string();
            if is_protected_portable_container(&child_str, registered_roots)
                || !is_safe_portable_child_target(&child_str, registered_roots)
            {
                continue;
            }
            let primary_executable = find_primary_executable(&child_path);
            let Some(name) = child_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if primary_executable.is_none() {
                continue;
            }
            let size_res = calculate_directory_size(
                &child_path,
                &cancel,
                SizeLimits {
                    max_entries: 4_000,
                    max_depth: 6,
                },
            );
            let size_kb = Some(size_res.bytes / 1024);
            results.push(PortableAppEntry {
                id: format!("portable:{}", name.to_ascii_lowercase()),
                name: name.to_string(),
                container_root: PathBuf::from(root_str),
                app_folder: child_path,
                primary_executable,
                estimated_size_kb: size_kb,
            });
        }
    }

    results.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    results
}

fn find_primary_executable(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in entries.flatten().take(128) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !name.contains("unins") && !name.contains("update") {
                return Some(path);
            }
            if best.is_none() {
                best = Some(path);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_child_portable_apps_and_never_targets_container_root() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("PortableTools");
        let app_dir = root.join("ContosoNote");
        let non_app_dir = root.join("EmptyFolder");
        fs::create_dir_all(&app_dir).expect("mkdir");
        fs::create_dir_all(&non_app_dir).expect("mkdir");
        fs::write(app_dir.join("ContosoNote.exe"), b"MZ\x90\x00").expect("exe");

        let roots = vec![root.display().to_string()];
        let discovered = discover_portable_apps(&roots);
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].name, "ContosoNote");
        assert_eq!(discovered[0].app_folder, app_dir);
        assert!(is_protected_portable_container(
            &root.display().to_string(),
            &roots
        ));
    }
}
