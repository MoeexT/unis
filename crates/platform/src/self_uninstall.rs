//! Locate unis-owned data and remove it during self-uninstall.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::PlatformError;

const MAX_CLEANUP_ENTRIES: usize = 20_000;
const MAX_CLEANUP_DEPTH: usize = 32;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Paths owned by unis that self-uninstall may clean.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelfUninstallTargets {
    pub settings_file: Option<PathBuf>,
    pub history_file: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub logs_dir: Option<PathBuf>,
    pub ipc_dir: Option<PathBuf>,
    pub backups_dir: Option<PathBuf>,
    sandbox_root: Option<PathBuf>,
    remove_roaming_root: Option<PathBuf>,
    remove_local_root: Option<PathBuf>,
}

/// What self-uninstall removed, and whether backups remain in quarantine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelfUninstallReport {
    pub removed_settings: bool,
    pub removed_history: bool,
    pub removed_cache: bool,
    pub removed_logs: bool,
    pub removed_ipc: bool,
    pub preserved_backups: bool,
}

impl SelfUninstallReport {
    pub fn removed_any(&self) -> bool {
        self.removed_settings
            || self.removed_history
            || self.removed_cache
            || self.removed_logs
            || self.removed_ipc
    }
}

/// Resolve the standard per-user locations, or the sandbox equivalents.
pub fn default_self_uninstall_targets() -> Result<SelfUninstallTargets, PlatformError> {
    self_uninstall_targets_with(
        std::env::var_os("UNIS_SANDBOX_ROOT").as_deref(),
        std::env::var_os("APPDATA").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
    )
}

/// Pure path resolution for self-uninstall targets.
pub fn self_uninstall_targets_with(
    sandbox_root: Option<&OsStr>,
    roaming_app_data: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Result<SelfUninstallTargets, PlatformError> {
    if let Some(root) = absolute_base(sandbox_root)? {
        return Ok(SelfUninstallTargets {
            settings_file: Some(root.join("settings.json")),
            history_file: Some(root.join("history.json")),
            cache_dir: Some(root.join("cache")),
            logs_dir: Some(root.join("logs")),
            ipc_dir: Some(root.join("ipc")),
            backups_dir: Some(root.join("backups")),
            sandbox_root: Some(root.to_path_buf()),
            remove_roaming_root: None,
            remove_local_root: None,
        });
    }

    let roaming = absolute_base(roaming_app_data)?;
    let local = absolute_base(local_app_data)?;
    if roaming.is_none() && local.is_none() {
        return Err(PlatformError::SelfUninstallUnavailable);
    }

    let roaming_root = roaming.map(|base| base.join("unis"));
    let local_root = local.map(|base| base.join("unis"));
    Ok(SelfUninstallTargets {
        settings_file: roaming_root.as_ref().map(|root| root.join("settings.json")),
        history_file: local_root.as_ref().map(|root| root.join("history.json")),
        cache_dir: local_root.as_ref().map(|root| root.join("cache")),
        logs_dir: local_root.as_ref().map(|root| root.join("logs")),
        ipc_dir: local_root.as_ref().map(|root| root.join("ipc")),
        backups_dir: local_root.as_ref().map(|root| root.join("backups")),
        sandbox_root: None,
        remove_roaming_root: roaming_root,
        remove_local_root: local_root,
    })
}

/// Remove settings, cache, logs, and IPC files; quarantine backups are kept.
pub fn clean_self_data(
    targets: &SelfUninstallTargets,
) -> Result<SelfUninstallReport, PlatformError> {
    crate::logging::close_log_handle();
    validate_targets(targets)?;
    preflight_targets(targets)?;
    let mut report = SelfUninstallReport {
        preserved_backups: targets.backups_dir.as_deref().is_some_and(backups_present),
        ..SelfUninstallReport::default()
    };
    let mut remaining = MAX_CLEANUP_ENTRIES;
    let mut first_error = None;

    if let Some(path) = &targets.settings_file
        && let Err(error) = remove_owned_file(path, &mut report.removed_settings)
    {
        first_error = Some(error);
    }
    if let Some(path) = &targets.history_file
        && let Err(error) = remove_owned_file(path, &mut report.removed_history)
    {
        first_error = Some(error);
    }
    clean_owned_directory(
        targets.cache_dir.as_deref(),
        &mut report.removed_cache,
        &mut remaining,
        &mut first_error,
    );
    clean_owned_directory(
        targets.logs_dir.as_deref(),
        &mut report.removed_logs,
        &mut remaining,
        &mut first_error,
    );
    clean_owned_directory(
        targets.ipc_dir.as_deref(),
        &mut report.removed_ipc,
        &mut remaining,
        &mut first_error,
    );

    if let Some(error) = first_error {
        return Err(error);
    }
    if let Some(root) = &targets.remove_roaming_root {
        remove_empty_owned_root(root);
    }
    if let Some(root) = &targets.remove_local_root {
        remove_empty_owned_root(root);
    }
    if targets.sandbox_root.is_none() {
        crate::integration::clean_user_integrations();
    }
    Ok(report)
}

/// Find `unins000.exe` beside the currently running installed executable.
pub fn installed_inno_uninstaller() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|current| find_inno_uninstaller(&current))
}

/// Pure sibling lookup used by production code and tests.
pub fn find_inno_uninstaller(current_exe: &Path) -> Option<PathBuf> {
    let candidate = current_exe.parent()?.join("unins000.exe");
    let metadata = fs::symlink_metadata(&candidate).ok()?;
    if metadata.is_file() && !is_reparse_point(&metadata) {
        Some(candidate)
    } else {
        None
    }
}

/// Start the interactive Inno uninstaller without waiting for it to finish.
pub fn launch_inno_uninstaller(program: &Path) -> Result<(), PlatformError> {
    std::process::Command::new(program)
        .spawn()
        .map(|_| ())
        .map_err(|error| PlatformError::ProcessLaunch {
            code: error.raw_os_error().unwrap_or(1) as u32,
        })
}

fn absolute_base(value: Option<&OsStr>) -> Result<Option<&Path>, PlatformError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = Path::new(value);
    if path.is_absolute() {
        Ok(Some(path))
    } else {
        Err(PlatformError::SelfUninstallUnavailable)
    }
}

fn backups_present(path: &Path) -> bool {
    if ensure_no_reparse_ancestors(path).is_err() {
        return false;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return false;
    }
    fs::read_dir(path)
        .ok()
        .is_some_and(|mut entries| entries.next().is_some())
}

fn clean_owned_directory(
    path: Option<&Path>,
    removed: &mut bool,
    remaining: &mut usize,
    first_error: &mut Option<PlatformError>,
) {
    let Some(path) = path else {
        return;
    };
    match remove_owned_directory(path, remaining) {
        Ok(value) => *removed = value,
        Err(error) => {
            if first_error.is_none() {
                *first_error = Some(error);
            }
        }
    }
}

fn remove_owned_file(path: &Path, removed: &mut bool) -> Result<(), PlatformError> {
    ensure_no_reparse_ancestors(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(PlatformError::SelfUninstallIo),
    };
    if !metadata.is_file() || is_reparse_point(&metadata) {
        return Err(PlatformError::SelfUninstallIo);
    }
    match fs::remove_file(path) {
        Ok(()) => *removed = true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(PlatformError::SelfUninstallIo),
    }
    Ok(())
}

fn remove_owned_directory(path: &Path, remaining: &mut usize) -> Result<bool, PlatformError> {
    ensure_no_reparse_ancestors(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(PlatformError::SelfUninstallIo),
    };
    if !metadata.is_dir() || is_reparse_point(&metadata) {
        return Err(PlatformError::SelfUninstallIo);
    }
    remove_directory_contents(path, 0, remaining)?;
    match fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(PlatformError::SelfUninstallIo),
    }
}

fn remove_directory_contents(
    directory: &Path,
    depth: usize,
    remaining: &mut usize,
) -> Result<(), PlatformError> {
    if depth >= MAX_CLEANUP_DEPTH {
        return Err(PlatformError::SelfUninstallIo);
    }
    let entries = fs::read_dir(directory).map_err(|_| PlatformError::SelfUninstallIo)?;
    for entry in entries {
        if *remaining == 0 {
            return Err(PlatformError::SelfUninstallIo);
        }
        *remaining -= 1;
        let entry = entry.map_err(|_| PlatformError::SelfUninstallIo)?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|_| PlatformError::SelfUninstallIo)?;
        if is_reparse_point(&metadata) {
            return Err(PlatformError::SelfUninstallIo);
        }
        if metadata.is_dir() {
            remove_directory_contents(&path, depth + 1, remaining)?;
            fs::remove_dir(&path).map_err(|_| PlatformError::SelfUninstallIo)?;
        } else if metadata.is_file() {
            fs::remove_file(&path).map_err(|_| PlatformError::SelfUninstallIo)?;
        } else {
            return Err(PlatformError::SelfUninstallIo);
        }
    }
    Ok(())
}

fn remove_empty_owned_root(root: &Path) {
    let Ok(metadata) = fs::symlink_metadata(root) else {
        return;
    };
    if metadata.is_dir() && !is_reparse_point(&metadata) {
        let _ = fs::remove_dir(root);
    }
}

fn validate_targets(targets: &SelfUninstallTargets) -> Result<(), PlatformError> {
    if let Some(root) = &targets.sandbox_root {
        if !root.is_absolute()
            || targets.remove_roaming_root.is_some()
            || targets.remove_local_root.is_some()
        {
            return Err(PlatformError::SelfUninstallUnavailable);
        }
        return ensure_children_of(root, targets);
    }

    if targets
        .remove_roaming_root
        .as_deref()
        .is_some_and(|root| !root.is_absolute())
        || targets
            .remove_local_root
            .as_deref()
            .is_some_and(|root| !root.is_absolute())
    {
        return Err(PlatformError::SelfUninstallUnavailable);
    }
    if !matches_target(
        targets.settings_file.as_deref(),
        targets.remove_roaming_root.as_deref(),
        "settings.json",
    ) {
        return Err(PlatformError::SelfUninstallUnavailable);
    }
    let local = targets.remove_local_root.as_deref();
    if !matches_target(targets.history_file.as_deref(), local, "history.json") {
        return Err(PlatformError::SelfUninstallUnavailable);
    }
    if !matches_target(targets.cache_dir.as_deref(), local, "cache")
        || !matches_target(targets.logs_dir.as_deref(), local, "logs")
        || !matches_target(targets.ipc_dir.as_deref(), local, "ipc")
        || !matches_target(targets.backups_dir.as_deref(), local, "backups")
    {
        return Err(PlatformError::SelfUninstallUnavailable);
    }
    Ok(())
}

fn ensure_children_of(root: &Path, targets: &SelfUninstallTargets) -> Result<(), PlatformError> {
    if matches_target(
        targets.settings_file.as_deref(),
        Some(root),
        "settings.json",
    ) && matches_target(targets.cache_dir.as_deref(), Some(root), "cache")
        && matches_target(targets.history_file.as_deref(), Some(root), "history.json")
        && matches_target(targets.logs_dir.as_deref(), Some(root), "logs")
        && matches_target(targets.ipc_dir.as_deref(), Some(root), "ipc")
        && matches_target(targets.backups_dir.as_deref(), Some(root), "backups")
    {
        Ok(())
    } else {
        Err(PlatformError::SelfUninstallUnavailable)
    }
}

fn matches_target(path: Option<&Path>, root: Option<&Path>, name: &str) -> bool {
    match (path, root) {
        (Some(path), Some(root)) => path == root.join(name),
        (None, _) => true,
        (Some(_), None) => false,
    }
}

fn preflight_targets(targets: &SelfUninstallTargets) -> Result<(), PlatformError> {
    for file in [
        targets.settings_file.as_deref(),
        targets.history_file.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        ensure_no_reparse_ancestors(file)?;
        ensure_optional_kind(file, false)?;
    }
    for directory in [
        targets.cache_dir.as_deref(),
        targets.logs_dir.as_deref(),
        targets.ipc_dir.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        ensure_no_reparse_ancestors(directory)?;
        ensure_optional_kind(directory, true)?;
    }
    Ok(())
}

fn ensure_optional_kind(path: &Path, directory: bool) -> Result<(), PlatformError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let matches = if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            };
            if matches && !is_reparse_point(&metadata) {
                Ok(())
            } else {
                Err(PlatformError::SelfUninstallIo)
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PlatformError::SelfUninstallIo),
    }
}

fn ensure_no_reparse_ancestors(path: &Path) -> Result<(), PlatformError> {
    let ancestors: Vec<&Path> = path.ancestors().skip(1).collect();
    for ancestor in ancestors.into_iter().rev() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_reparse_point(&metadata) => {
                return Err(PlatformError::SelfUninstallIo);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(PlatformError::SelfUninstallIo),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    #[cfg(windows)]
    use std::process::{Command, Stdio};

    use tempfile::tempdir;

    use super::*;

    fn sandbox_targets(root: &Path) -> SelfUninstallTargets {
        self_uninstall_targets_with(Some(root.as_os_str()), None, None).expect("sandbox targets")
    }

    #[test]
    fn resolves_sandbox_and_per_user_targets() {
        let sandbox = self_uninstall_targets_with(
            Some(OsStr::new(r"C:\Sandbox")),
            Some(OsStr::new(r"C:\Users\Contoso\AppData\Roaming")),
            Some(OsStr::new(r"C:\Users\Contoso\AppData\Local")),
        )
        .expect("sandbox");
        assert_eq!(
            sandbox.settings_file,
            Some(PathBuf::from(r"C:\Sandbox\settings.json"))
        );
        assert_eq!(
            sandbox.history_file,
            Some(PathBuf::from(r"C:\Sandbox\history.json"))
        );
        assert_eq!(sandbox.cache_dir, Some(PathBuf::from(r"C:\Sandbox\cache")));
        assert_eq!(sandbox.logs_dir, Some(PathBuf::from(r"C:\Sandbox\logs")));
        assert_eq!(sandbox.ipc_dir, Some(PathBuf::from(r"C:\Sandbox\ipc")));
        assert_eq!(
            sandbox.backups_dir,
            Some(PathBuf::from(r"C:\Sandbox\backups"))
        );
        assert_eq!(sandbox.remove_roaming_root, None);
        assert_eq!(sandbox.remove_local_root, None);

        let user = self_uninstall_targets_with(
            None,
            Some(OsStr::new(r"C:\Users\Contoso\AppData\Roaming")),
            Some(OsStr::new(r"C:\Users\Contoso\AppData\Local")),
        )
        .expect("user targets");
        assert_eq!(
            user.settings_file,
            Some(PathBuf::from(
                r"C:\Users\Contoso\AppData\Roaming\unis\settings.json"
            ))
        );
        assert_eq!(
            user.cache_dir,
            Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local\unis\cache"))
        );
        assert_eq!(
            user.history_file,
            Some(PathBuf::from(
                r"C:\Users\Contoso\AppData\Local\unis\history.json"
            ))
        );
        assert_eq!(
            user.remove_roaming_root,
            Some(PathBuf::from(r"C:\Users\Contoso\AppData\Roaming\unis"))
        );
        assert_eq!(
            user.remove_local_root,
            Some(PathBuf::from(r"C:\Users\Contoso\AppData\Local\unis"))
        );
    }

    #[test]
    fn rejects_relative_or_missing_bases() {
        assert_eq!(
            self_uninstall_targets_with(Some(OsStr::new("relative")), None, None),
            Err(PlatformError::SelfUninstallUnavailable)
        );
        assert_eq!(
            self_uninstall_targets_with(None, None, None),
            Err(PlatformError::SelfUninstallUnavailable)
        );
    }

    #[test]
    fn cleans_owned_data_and_preserves_backups() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("sandbox");
        let targets = sandbox_targets(&root);
        fs::create_dir_all(root.join("cache").join("icons")).expect("cache dir");
        fs::create_dir_all(root.join("logs")).expect("logs dir");
        fs::create_dir_all(root.join("ipc")).expect("ipc dir");
        fs::create_dir_all(root.join("backups").join("1700-contoso")).expect("backups dir");
        fs::write(root.join("settings.json"), b"{}").expect("settings");
        fs::write(root.join("history.json"), b"{}").expect("history");
        fs::write(root.join("cache").join("icons").join("blob"), b"icon").expect("cache file");
        fs::write(root.join("logs").join("unis.log"), b"log").expect("log file");
        fs::write(root.join("ipc").join("request.json"), b"{}").expect("ipc file");
        fs::write(
            root.join("backups")
                .join("1700-contoso")
                .join("manifest.json"),
            b"{}",
        )
        .expect("backup manifest");
        fs::write(root.join("unrelated.txt"), b"keep").expect("unrelated file");

        let report = clean_self_data(&targets).expect("clean");
        assert!(report.removed_settings);
        assert!(report.removed_history);
        assert!(report.removed_cache);
        assert!(report.removed_logs);
        assert!(report.removed_ipc);
        assert!(report.preserved_backups);
        assert!(!root.join("settings.json").exists());
        assert!(!root.join("history.json").exists());
        assert!(!root.join("cache").exists());
        assert!(!root.join("logs").exists());
        assert!(!root.join("ipc").exists());
        assert!(
            root.join("backups")
                .join("1700-contoso")
                .join("manifest.json")
                .is_file()
        );
        assert_eq!(
            fs::read(root.join("unrelated.txt")).expect("unrelated"),
            b"keep"
        );

        let again = clean_self_data(&targets).expect("second clean");
        assert!(!again.removed_any());
        assert!(again.preserved_backups);
    }

    #[test]
    fn missing_targets_succeed_without_changes() {
        let dir = tempdir().expect("temp dir");
        let targets = sandbox_targets(&dir.path().join("missing"));
        let report = clean_self_data(&targets).expect("clean missing");
        assert!(!report.removed_any());
        assert!(!report.preserved_backups);
    }

    #[test]
    fn rejects_targets_outside_the_owned_roots() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("sandbox");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).expect("sandbox");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("keep.txt"), b"keep").expect("outside file");
        let mut targets = sandbox_targets(&root);
        targets.logs_dir = Some(outside.clone());
        assert_eq!(
            clean_self_data(&targets),
            Err(PlatformError::SelfUninstallUnavailable)
        );
        assert!(outside.join("keep.txt").is_file());
    }

    #[test]
    fn refuses_wrong_target_kinds_before_removing_anything() {
        let dir = tempdir().expect("temp dir");
        let root = dir.path().join("sandbox");
        let targets = sandbox_targets(&root);
        fs::create_dir_all(&root).expect("sandbox");
        fs::write(root.join("settings.json"), b"{}").expect("settings");
        fs::write(root.join("cache"), b"not a directory").expect("cache file");
        assert_eq!(
            clean_self_data(&targets),
            Err(PlatformError::SelfUninstallIo)
        );
        assert!(root.join("settings.json").is_file());
        assert_eq!(
            fs::read(root.join("cache")).expect("cache file"),
            b"not a directory"
        );
    }

    #[test]
    fn removes_empty_owned_parent_directories() {
        let dir = tempdir().expect("temp dir");
        let roaming = dir.path().join("Roaming");
        let local = dir.path().join("Local");
        let targets =
            self_uninstall_targets_with(None, Some(roaming.as_os_str()), Some(local.as_os_str()))
                .expect("targets");
        fs::create_dir_all(roaming.join("unis")).expect("roaming unis");
        fs::create_dir_all(local.join("unis").join("logs")).expect("local unis");
        fs::write(roaming.join("unis").join("settings.json"), b"{}").expect("settings");
        fs::write(local.join("unis").join("logs").join("a.log"), b"log").expect("log");
        clean_self_data(&targets).expect("clean");
        assert!(!roaming.join("unis").exists());
        assert!(!local.join("unis").exists());
        assert!(roaming.is_dir());
        assert!(local.is_dir());
    }

    #[test]
    fn finds_only_a_sibling_regular_uninstaller() {
        let dir = tempdir().expect("temp dir");
        let app = dir.path().join("app");
        fs::create_dir_all(&app).expect("app dir");
        let exe = app.join("unis.exe");
        let uninstaller = app.join("unins000.exe");
        fs::write(&exe, b"exe").expect("exe");
        assert_eq!(find_inno_uninstaller(&exe), None);
        fs::write(&uninstaller, b"uninstaller").expect("uninstaller");
        assert_eq!(find_inno_uninstaller(&exe), Some(uninstaller.clone()));
        fs::remove_file(&uninstaller).expect("remove uninstaller");
        fs::create_dir(&uninstaller).expect("uninstaller dir");
        assert_eq!(find_inno_uninstaller(&exe), None);
    }

    #[cfg(windows)]
    #[test]
    fn refuses_reparse_points_without_touching_outside_files() {
        let dir = tempdir().expect("temp dir");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("secret.txt"), b"secret").expect("secret");

        let root = dir.path().join("sandbox");
        fs::create_dir_all(root.join("cache")).expect("cache");
        fs::create_dir_all(root.join("logs")).expect("logs");
        fs::write(root.join("settings.json"), b"{}").expect("settings");
        fs::write(root.join("logs").join("unis.log"), b"log").expect("log");
        let link = root.join("cache").join("linked");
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

        let targets = sandbox_targets(&root);
        assert_eq!(
            clean_self_data(&targets),
            Err(PlatformError::SelfUninstallIo)
        );
        assert!(link.exists());
        assert_eq!(
            fs::read(outside.join("secret.txt")).expect("secret"),
            b"secret"
        );
        assert!(!root.join("settings.json").exists());
        assert!(!root.join("logs").exists());
    }

    #[cfg(windows)]
    #[test]
    fn refuses_a_reparse_point_cleanup_root() {
        let dir = tempdir().expect("temp dir");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("secret.txt"), b"secret").expect("secret");

        let root = dir.path().join("sandbox");
        fs::create_dir_all(&root).expect("sandbox");
        fs::write(root.join("settings.json"), b"{}").expect("settings");
        let cache = root.join("cache");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&cache)
            .arg(&outside)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run mklink");
        if !status.success() {
            return;
        }

        let targets = sandbox_targets(&root);
        assert_eq!(
            clean_self_data(&targets),
            Err(PlatformError::SelfUninstallIo)
        );
        assert_eq!(
            fs::read(outside.join("secret.txt")).expect("secret"),
            b"secret"
        );
        assert!(root.join("settings.json").is_file());
    }
}
