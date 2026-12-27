//! Bounded, cancellable, reparse-safe background disk sizing and true footprint breakdown.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use unis_core::{DiskFootprintBreakdown, SemanticCategory, classify_semantic_path};

/// Bounds protecting background directory walks against runaway or adversarial trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeLimits {
    pub max_entries: usize,
    pub max_depth: usize,
}

impl Default for SizeLimits {
    fn default() -> Self {
        Self {
            max_entries: 50_000,
            max_depth: 24,
        }
    }
}

/// Summary produced by a bounded directory size scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectorySizeResult {
    pub bytes: u64,
    pub files: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

/// Sum file bytes under `root` without following symlinks or NTFS junctions.
pub fn calculate_directory_size(
    root: &Path,
    cancel: &AtomicBool,
    limits: SizeLimits,
) -> DirectorySizeResult {
    let mut result = DirectorySizeResult::default();
    let mut seen_entries = 0usize;
    walk_dir(root, 0, cancel, limits, &mut seen_entries, &mut result);
    result
}

/// Calculate a per-app storage breakdown across program files, user data, and caches/logs.
pub fn calculate_app_footprint(
    install_location: Option<&Path>,
    associated_paths: &[PathBuf],
    cancel: &AtomicBool,
    limits: SizeLimits,
) -> DiskFootprintBreakdown {
    let mut breakdown = DiskFootprintBreakdown::default();
    let mut seen_entries = 0usize;

    if let Some(install_dir) = install_location {
        walk_categorized(
            install_dir,
            install_dir,
            true,
            0,
            cancel,
            limits,
            &mut seen_entries,
            &mut breakdown,
        );
    }

    for path in associated_paths {
        if cancel.load(Ordering::SeqCst) || seen_entries >= limits.max_entries {
            break;
        }
        walk_categorized(
            path,
            path,
            false,
            0,
            cancel,
            limits,
            &mut seen_entries,
            &mut breakdown,
        );
    }

    breakdown
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn walk_dir(
    path: &Path,
    depth: usize,
    cancel: &AtomicBool,
    limits: SizeLimits,
    seen: &mut usize,
    out: &mut DirectorySizeResult,
) {
    if cancel.load(Ordering::SeqCst) {
        out.cancelled = true;
        return;
    }
    if depth > limits.max_depth || *seen >= limits.max_entries {
        out.truncated = true;
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if is_reparse_or_symlink(&meta) {
        return;
    }
    *seen += 1;
    if meta.is_file() {
        out.bytes = out.bytes.saturating_add(meta.len());
        out.files += 1;
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            return;
        }
        if *seen >= limits.max_entries {
            out.truncated = true;
            return;
        }
        walk_dir(&entry.path(), depth + 1, cancel, limits, seen, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_categorized(
    base: &Path,
    path: &Path,
    inside_install_dir: bool,
    depth: usize,
    cancel: &AtomicBool,
    limits: SizeLimits,
    seen: &mut usize,
    breakdown: &mut DiskFootprintBreakdown,
) {
    if cancel.load(Ordering::SeqCst) || depth > limits.max_depth || *seen >= limits.max_entries {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if is_reparse_or_symlink(&meta) {
        return;
    }
    *seen += 1;
    if meta.is_file() {
        let relative = path.strip_prefix(base).unwrap_or(path);
        let semantic = classify_semantic_path(relative);
        let effective = if inside_install_dir && matches!(semantic, SemanticCategory::Other) {
            SemanticCategory::ProgramBinary
        } else {
            semantic
        };
        breakdown.add_categorized(effective, meta.len());
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if cancel.load(Ordering::SeqCst) || *seen >= limits.max_entries {
            return;
        }
        walk_categorized(
            base,
            &entry.path(),
            inside_install_dir,
            depth + 1,
            cancel,
            limits,
            seen,
            breakdown,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_true_disk_footprint_breakdown_safely() {
        let temp = tempfile::tempdir().expect("tempdir");
        let install = temp.path().join("Program");
        let data = temp.path().join("AppData");
        fs::create_dir_all(install.join("bin")).expect("mkdir");
        fs::create_dir_all(data.join("Saves")).expect("mkdir");
        fs::create_dir_all(data.join("Cache")).expect("mkdir");
        fs::create_dir_all(data.join("Logs")).expect("mkdir");

        fs::write(install.join("bin").join("app.exe"), vec![0u8; 1000]).expect("write");
        fs::write(data.join("Saves").join("slot1.sav"), vec![0u8; 400]).expect("write");
        fs::write(data.join("Cache").join("gpu.cache"), vec![0u8; 250]).expect("write");
        fs::write(data.join("Logs").join("run.log"), vec![0u8; 50]).expect("write");

        let cancel = AtomicBool::new(false);
        let bd = calculate_app_footprint(Some(&install), &[data], &cancel, SizeLimits::default());
        assert_eq!(bd.program_bytes, 1000);
        assert_eq!(bd.user_data_bytes, 400);
        assert_eq!(bd.cache_and_logs_bytes, 300);
        assert_eq!(bd.total_bytes(), 1700);
    }
}
