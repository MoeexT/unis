//! Graphics startup crash-marker (WARP fallback) and startup self-healing for stale
//! `.staging-*` quarantine folders and leftover IPC files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use unis_core::build_info;

/// Marker file guarding GPU initialization. If a previous launch crashed before painting
/// its first frame, the pending marker survives and triggers automatic WARP fallback.
#[derive(Debug, Clone)]
pub struct GraphicsStartupGuard {
    marker_path: PathBuf,
    fallback_to_warp: bool,
}

impl GraphicsStartupGuard {
    /// Inspect and arm the graphics-startup marker inside `state_dir`.
    /// Returns whether software rendering (WARP) should be activated for this launch.
    pub fn arm(state_dir: &Path, user_forced_warp: bool) -> Self {
        let _ = fs::create_dir_all(state_dir);
        let marker_path = state_dir.join(format!("graphics-start-{}.pending", build_info::VERSION));
        let crashed_previously = marker_path.exists();
        let fallback_to_warp = user_forced_warp || crashed_previously;
        // Write the pending marker (cleared once the first window/frame succeeds).
        let _ = fs::write(&marker_path, b"pending");
        Self {
            marker_path,
            fallback_to_warp,
        }
    }

    /// True if WARP software rendering should be enabled for this launch.
    pub fn should_use_warp(&self) -> bool {
        self.fallback_to_warp
    }

    /// Clear the pending marker once graphics initialization succeeded.
    pub fn mark_succeeded(&self) {
        let _ = fs::remove_file(&self.marker_path);
    }
}

/// Enable software rendering environment overrides (WARP / fallback adapter).
///
/// Must be called early on the main thread before GPUI initializes DirectX/wgpu
/// or spawns background worker threads.
pub fn apply_software_rendering_env() {
    // SAFETY: Called once during single-threaded startup before spawning worker threads.
    unsafe {
        std::env::set_var("WGPU_FORCE_FALLBACK_ADAPTER", "1");
    }
    // SAFETY: Called once during single-threaded startup before spawning worker threads.
    unsafe {
        std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
    }
}

/// Summary of stale runtime artifacts recovered on startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelfHealReport {
    pub removed_staging_dirs: usize,
    pub removed_ipc_files: usize,
}

/// Clean up stale `.staging-*` quarantine directories (left by an interrupted backup)
/// and stale IPC files older than `max_age`. Published backup folders are NEVER touched.
pub fn recover_stale_runtime_artifacts(
    backup_root: Option<&Path>,
    ipc_dir: Option<&Path>,
    max_age: Duration,
) -> SelfHealReport {
    let mut report = SelfHealReport::default();
    let now = SystemTime::now();

    if let Some(root) = backup_root
        && let Ok(entries) = fs::read_dir(root)
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(".staging-") {
                continue;
            }
            let path = entry.path();
            if is_older_than(&path, now, max_age) && fs::remove_dir_all(&path).is_ok() {
                report.removed_staging_dirs += 1;
            }
        }
    }

    if let Some(ipc) = ipc_dir
        && let Ok(entries) = fs::read_dir(ipc)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if is_older_than(&path, now, max_age) && fs::remove_file(&path).is_ok() {
                report.removed_ipc_files += 1;
            }
        }
    }

    report
}

fn is_older_than(path: &Path, now: SystemTime, max_age: Duration) -> bool {
    if max_age.is_zero() {
        return true;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    now.duration_since(modified).unwrap_or_default() >= max_age
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_marker_triggers_warp_after_crash_and_clears_on_success() {
        let temp = tempfile::tempdir().expect("tempdir");
        // First launch: no prior marker -> no WARP.
        let first = GraphicsStartupGuard::arm(temp.path(), false);
        assert!(!first.should_use_warp());
        // Simulate crash before mark_succeeded() — marker remains on disk.

        // Second launch: sees pending marker -> triggers WARP fallback!
        let second = GraphicsStartupGuard::arm(temp.path(), false);
        assert!(second.should_use_warp());
        second.mark_succeeded();

        // Third launch: marker was cleared -> normal GPU rendering again.
        let third = GraphicsStartupGuard::arm(temp.path(), false);
        assert!(!third.should_use_warp());
    }

    #[test]
    fn self_heal_removes_stale_staging_and_ipc_without_touching_published_backups() {
        let temp = tempfile::tempdir().expect("tempdir");
        let backups = temp.path().join("backups");
        let ipc = temp.path().join("ipc");
        fs::create_dir_all(backups.join(".staging-aborted")).expect("mkdir");
        fs::create_dir_all(backups.join("1700000000-contoso")).expect("mkdir");
        fs::create_dir_all(&ipc).expect("mkdir");
        fs::write(ipc.join("stale-req.json"), b"{}").expect("write");

        let report = recover_stale_runtime_artifacts(Some(&backups), Some(&ipc), Duration::ZERO);
        assert_eq!(report.removed_staging_dirs, 1);
        assert_eq!(report.removed_ipc_files, 1);
        assert!(!backups.join(".staging-aborted").exists());
        assert!(backups.join("1700000000-contoso").exists());
        assert!(!ipc.join("stale-req.json").exists());
    }
}
