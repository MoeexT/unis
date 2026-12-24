//! Occupancy detection through the Windows Restart Manager.
//!
//! Files are queried in bounded batches and failures are split until a single
//! unreadable file is isolated. Directories also get a delete-access handle
//! probe, because a process whose current directory is the target holds no
//! file that Restart Manager could report.

use std::path::PathBuf;
use std::time::Duration;

use unis_core::PathInspection;

/// Limits that keep a single occupancy scan bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OccupancyLimits {
    /// Total filesystem entries (files and directories) visited by one scan.
    pub max_entries: usize,
    /// Maximum directory nesting depth relative to a target root.
    pub max_depth: usize,
    /// Overall time budget for walking and querying.
    pub max_time: Duration,
}

impl Default for OccupancyLimits {
    fn default() -> Self {
        Self {
            max_entries: 20_000,
            max_depth: 32,
            max_time: Duration::from_secs(8),
        }
    }
}

/// Reports whether filesystem paths are held open by running processes.
pub trait OccupancyChecker {
    /// Inspect each path and return one observation per input path.
    fn inspect(&self, paths: &[PathBuf]) -> Vec<PathInspection>;
}

/// The real Windows implementation backed by the Restart Manager.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsOccupancyChecker {
    limits: OccupancyLimits,
}

impl WindowsOccupancyChecker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(limits: OccupancyLimits) -> Self {
        Self { limits }
    }
}

impl OccupancyChecker for WindowsOccupancyChecker {
    fn inspect(&self, paths: &[PathBuf]) -> Vec<PathInspection> {
        #[cfg(windows)]
        {
            system::inspect(paths, self.limits)
        }
        #[cfg(not(windows))]
        {
            let _ = self.limits;
            paths
                .iter()
                .cloned()
                .map(|path| {
                    PathInspection::failed(path, unis_core::OccupancyUnknownReason::Unsupported)
                })
                .collect()
        }
    }
}

#[cfg(windows)]
mod system {
    use std::collections::VecDeque;
    use std::fs;
    use std::io;
    use std::os::windows::fs::MetadataExt as _;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use unis_core::{OccupancyUnknownReason, OccupierKind, OccupyingProcess, PathInspection};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_MORE_DATA, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_APP_TYPE, RM_PROCESS_INFO, RmConsole, RmCritical, RmEndSession,
        RmExplorer, RmGetList, RmMainWindow, RmOtherWindow, RmRegisterResources, RmService,
        RmStartSession,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::OccupancyLimits;
    use crate::windows_error_code;

    const REGISTER_BATCH: usize = 500;
    const GET_LIST_ATTEMPTS: usize = 6;

    pub fn inspect(paths: &[PathBuf], limits: OccupancyLimits) -> Vec<PathInspection> {
        let deadline = Instant::now() + limits.max_time;
        let mut remaining_entries = limits.max_entries;
        paths
            .iter()
            .map(|path| {
                inspect_path_with(
                    path,
                    limits.max_depth,
                    deadline,
                    &mut remaining_entries,
                    &query_once,
                )
            })
            .collect()
    }

    fn inspect_path_with(
        path: &Path,
        max_depth: usize,
        deadline: Instant,
        remaining_entries: &mut usize,
        query_once: &impl Fn(&[PathBuf]) -> Result<Vec<OccupyingProcess>, u32>,
    ) -> PathInspection {
        if Instant::now() >= deadline {
            return PathInspection::failed(path, OccupancyUnknownReason::TimedOut);
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return PathInspection::missing(path);
            }
            Err(error) => return PathInspection::failed(path, io_reason(&error)),
        };
        if is_reparse_point(&metadata) {
            return PathInspection::failed(path, OccupancyUnknownReason::ReparsePoint);
        }

        let mut directory_in_use = false;
        let mut incomplete = None;
        let files = if metadata.is_dir() {
            if !consume_entry(remaining_entries) {
                return PathInspection::failed(path, OccupancyUnknownReason::TooManyEntries);
            }
            if probe_directory(path) == DirectoryProbe::Busy {
                directory_in_use = true;
            }
            let walk = walk_directory(path, max_depth, deadline, remaining_entries);
            if let Some(reason) = walk.failed {
                return PathInspection::failed(path, reason);
            }
            directory_in_use |= walk.directory_in_use;
            incomplete = walk.incomplete;
            walk.files
        } else {
            if !consume_entry(remaining_entries) {
                return PathInspection::failed(path, OccupancyUnknownReason::TooManyEntries);
            }
            vec![path.to_path_buf()]
        };

        let mut query = QueryResult::default();
        query_files_with(&files, deadline, query_once, &mut query);
        if incomplete.is_none() {
            incomplete = query.incomplete;
        }
        if !query.processes.is_empty() || directory_in_use {
            PathInspection::inspected(path, query.processes, directory_in_use, incomplete)
        } else if let Some(reason) = incomplete {
            PathInspection::failed(path, reason)
        } else {
            PathInspection::inspected(path, Vec::new(), false, None)
        }
    }

    fn consume_entry(remaining_entries: &mut usize) -> bool {
        if *remaining_entries == 0 {
            return false;
        }
        *remaining_entries -= 1;
        true
    }

    fn merge_incomplete(slot: &mut Option<OccupancyUnknownReason>, reason: OccupancyUnknownReason) {
        if slot.is_none() {
            *slot = Some(reason);
        }
    }

    fn io_reason(error: &io::Error) -> OccupancyUnknownReason {
        if error.kind() == io::ErrorKind::PermissionDenied
            || error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32)
        {
            OccupancyUnknownReason::AccessDenied
        } else {
            OccupancyUnknownReason::IoError
        }
    }

    fn is_reparse_point(metadata: &fs::Metadata) -> bool {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DirectoryProbe {
        Free,
        Busy,
        Unavailable,
    }

    /// A directory opened for deletion denies the DELETE share to current-directory handles.
    fn probe_directory(path: &Path) -> DirectoryProbe {
        let wide = wide_path(path);
        // SAFETY: `wide` is a NUL-terminated path that lives for the call, and
        // no security attributes or template handle are passed.
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                DELETE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        };
        match result {
            Ok(handle) => {
                // SAFETY: `handle` came from a successful CreateFileW call and
                // is not used afterwards.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                DirectoryProbe::Free
            }
            Err(error) if windows_error_code(&error) == ERROR_SHARING_VIOLATION.0 => {
                DirectoryProbe::Busy
            }
            Err(_) => DirectoryProbe::Unavailable,
        }
    }

    struct DirectoryWalk {
        files: Vec<PathBuf>,
        directory_in_use: bool,
        incomplete: Option<OccupancyUnknownReason>,
        failed: Option<OccupancyUnknownReason>,
    }

    fn walk_directory(
        root: &Path,
        max_depth: usize,
        deadline: Instant,
        remaining_entries: &mut usize,
    ) -> DirectoryWalk {
        let mut walk = DirectoryWalk {
            files: Vec::new(),
            directory_in_use: false,
            incomplete: None,
            failed: None,
        };
        let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
        queue.push_back((root.to_path_buf(), 0));
        while let Some((directory, depth)) = queue.pop_front() {
            if Instant::now() >= deadline {
                merge_incomplete(&mut walk.incomplete, OccupancyUnknownReason::TimedOut);
                break;
            }
            let read_dir = match fs::read_dir(&directory) {
                Ok(read_dir) => read_dir,
                Err(error) => {
                    let reason = io_reason(&error);
                    if directory == root {
                        walk.failed = Some(reason);
                        return walk;
                    }
                    merge_incomplete(&mut walk.incomplete, reason);
                    continue;
                }
            };

            let mut entries = Vec::new();
            for entry in read_dir {
                if Instant::now() >= deadline {
                    merge_incomplete(&mut walk.incomplete, OccupancyUnknownReason::TimedOut);
                    return walk;
                }
                match entry {
                    Ok(entry) => entries.push(entry),
                    Err(error) => merge_incomplete(&mut walk.incomplete, io_reason(&error)),
                }
            }
            entries.sort_by_cached_key(|entry| entry.file_name());

            for entry in entries {
                if Instant::now() >= deadline {
                    merge_incomplete(&mut walk.incomplete, OccupancyUnknownReason::TimedOut);
                    return walk;
                }
                let metadata = match entry.metadata() {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        merge_incomplete(&mut walk.incomplete, io_reason(&error));
                        continue;
                    }
                };
                if is_reparse_point(&metadata) {
                    continue;
                }
                if metadata.is_dir() {
                    if depth >= max_depth {
                        merge_incomplete(&mut walk.incomplete, OccupancyUnknownReason::TooDeep);
                        continue;
                    }
                    if !consume_entry(remaining_entries) {
                        merge_incomplete(
                            &mut walk.incomplete,
                            OccupancyUnknownReason::TooManyEntries,
                        );
                        return walk;
                    }
                    if probe_directory(&entry.path()) == DirectoryProbe::Busy {
                        walk.directory_in_use = true;
                    }
                    queue.push_back((entry.path(), depth + 1));
                } else if metadata.is_file() {
                    if !consume_entry(remaining_entries) {
                        merge_incomplete(
                            &mut walk.incomplete,
                            OccupancyUnknownReason::TooManyEntries,
                        );
                        return walk;
                    }
                    walk.files.push(entry.path());
                }
            }
        }
        walk
    }

    #[derive(Default)]
    struct QueryResult {
        processes: Vec<OccupyingProcess>,
        incomplete: Option<OccupancyUnknownReason>,
    }

    fn query_files_with(
        files: &[PathBuf],
        deadline: Instant,
        query_once: &impl Fn(&[PathBuf]) -> Result<Vec<OccupyingProcess>, u32>,
        result: &mut QueryResult,
    ) {
        if files.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            merge_incomplete(&mut result.incomplete, OccupancyUnknownReason::TimedOut);
            return;
        }
        match query_once(files) {
            Ok(processes) => result.processes.extend(processes),
            Err(code) => {
                if files.len() == 1 {
                    merge_incomplete(&mut result.incomplete, reason_for_query_code(code));
                } else {
                    let (left, right) = files.split_at(files.len() / 2);
                    query_files_with(left, deadline, query_once, result);
                    query_files_with(right, deadline, query_once, result);
                }
            }
        }
    }

    fn reason_for_query_code(code: u32) -> OccupancyUnknownReason {
        if code == ERROR_ACCESS_DENIED.0 {
            OccupancyUnknownReason::AccessDenied
        } else {
            OccupancyUnknownReason::QueryFailed { code }
        }
    }

    struct RmSession(u32);

    impl Drop for RmSession {
        fn drop(&mut self) {
            // SAFETY: the session handle was returned by RmStartSession and is
            // ended exactly once here.
            unsafe {
                let _ = RmEndSession(self.0);
            }
        }
    }

    fn query_once(files: &[PathBuf]) -> Result<Vec<OccupyingProcess>, u32> {
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let mut handle = 0u32;
        // SAFETY: `key` has the required CCH_RM_SESSION_KEY + 1 UTF-16 slots
        // and `handle` is a valid out pointer.
        let code = unsafe { RmStartSession(&mut handle, None, PWSTR(key.as_mut_ptr())) };
        if code != ERROR_SUCCESS {
            return Err(code.0);
        }
        let session = RmSession(handle);

        let wide_paths: Vec<Vec<u16>> = files.iter().map(|path| wide_path(path)).collect();
        for chunk in wide_paths.chunks(REGISTER_BATCH) {
            let names: Vec<PCWSTR> = chunk.iter().map(|path| PCWSTR(path.as_ptr())).collect();
            // SAFETY: every PCWSTR in `names` points at a NUL-terminated buffer
            // that stays alive for this call; no applications or services are registered.
            let code = unsafe { RmRegisterResources(session.0, Some(&names), None, None) };
            if code != ERROR_SUCCESS {
                return Err(code.0);
            }
        }

        let mut needed = 0u32;
        let mut count = 0u32;
        let mut reboot_reasons = 0u32;
        // SAFETY: a null buffer with zero count asks for the required entry count.
        let code = unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut count,
                None,
                &mut reboot_reasons,
            )
        };
        if code != ERROR_SUCCESS && code != ERROR_MORE_DATA {
            return Err(code.0);
        }
        if needed == 0 {
            return Ok(Vec::new());
        }

        for _ in 0..GET_LIST_ATTEMPTS {
            let mut infos = vec![RM_PROCESS_INFO::default(); needed as usize];
            let mut count = infos.len() as u32;
            let mut more_needed = 0u32;
            // SAFETY: `infos` has `count` writable entries and stays alive for
            // the duration of the call.
            let code = unsafe {
                RmGetList(
                    session.0,
                    &mut more_needed,
                    &mut count,
                    Some(infos.as_mut_ptr()),
                    &mut reboot_reasons,
                )
            };
            if code == ERROR_SUCCESS {
                infos.truncate(count.min(infos.len() as u32) as usize);
                return Ok(infos.iter().map(process_from_info).collect());
            }
            if code != ERROR_MORE_DATA {
                return Err(code.0);
            }
            needed = more_needed.max(count);
        }
        Err(ERROR_MORE_DATA.0)
    }

    fn process_from_info(info: &RM_PROCESS_INFO) -> OccupyingProcess {
        let start = (u64::from(info.Process.ProcessStartTime.dwHighDateTime) << 32)
            | u64::from(info.Process.ProcessStartTime.dwLowDateTime);
        let service_name = from_wide(&info.strServiceShortName);
        OccupyingProcess {
            process_id: info.Process.dwProcessId,
            start_time_ticks: start,
            app_name: from_wide(&info.strAppName),
            service_name: (!service_name.is_empty()).then_some(service_name),
            kind: occupier_kind(info.ApplicationType),
            restartable: info.bRestartable.as_bool(),
        }
    }

    fn occupier_kind(kind: RM_APP_TYPE) -> OccupierKind {
        if kind == RmMainWindow {
            OccupierKind::MainWindow
        } else if kind == RmOtherWindow {
            OccupierKind::OtherWindow
        } else if kind == RmService {
            OccupierKind::Service
        } else if kind == RmExplorer {
            OccupierKind::Explorer
        } else if kind == RmConsole {
            OccupierKind::Console
        } else if kind == RmCritical {
            OccupierKind::Critical
        } else {
            OccupierKind::Other
        }
    }

    fn from_wide(buffer: &[u16]) -> String {
        let length = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..length])
            .replace('\0', "")
            .trim()
            .to_string()
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt as _;

        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use std::cell::Cell;
        use std::fs;
        use std::os::windows::fs::OpenOptionsExt as _;
        use std::process::{Command, Stdio};
        use std::time::Duration;

        use parking_lot::Mutex;
        use tempfile::tempdir;
        use unis_core::{OccupancyUnknownReason, OccupierKind, PathInspectionOutcome};
        use windows::Win32::Storage::FileSystem::FILE_LIST_DIRECTORY;
        use windows::Win32::System::RestartManager::{RM_UNIQUE_PROCESS, RmUnknownApp};

        use super::*;
        use crate::occupancy::{OccupancyChecker, OccupancyLimits, WindowsOccupancyChecker};

        fn fake_info(
            pid: u32,
            start: u64,
            app_name: &str,
            service_name: &str,
            kind: RM_APP_TYPE,
            restartable: bool,
        ) -> RM_PROCESS_INFO {
            let mut info = RM_PROCESS_INFO {
                Process: RM_UNIQUE_PROCESS {
                    dwProcessId: pid,
                    ProcessStartTime: windows::Win32::Foundation::FILETIME {
                        dwLowDateTime: start as u32,
                        dwHighDateTime: (start >> 32) as u32,
                    },
                },
                ..RM_PROCESS_INFO::default()
            };
            for (slot, unit) in info.strAppName.iter_mut().zip(app_name.encode_utf16()) {
                *slot = unit;
            }
            for (slot, unit) in info
                .strServiceShortName
                .iter_mut()
                .zip(service_name.encode_utf16())
            {
                *slot = unit;
            }
            info.ApplicationType = kind;
            info.bRestartable = restartable.into();
            info
        }

        fn far_deadline() -> Instant {
            Instant::now() + Duration::from_secs(60)
        }

        #[test]
        fn collects_nested_files_and_skips_directory_junctions() {
            let dir = tempdir().expect("temp dir");
            let root = dir.path().join("Contoso");
            let outside = dir.path().join("Outside");
            fs::create_dir_all(root.join("data")).expect("fixture dirs");
            fs::create_dir_all(&outside).expect("outside dir");
            fs::write(root.join("app.exe"), b"binary").expect("fixture exe");
            fs::write(root.join("data").join("config.ini"), b"mode=test").expect("fixture config");
            fs::write(outside.join("secret.txt"), b"outside").expect("outside file");
            let link = root.join("linked");
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run mklink");

            let queried: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
            let query = |files: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> {
                queried.lock().extend(files.iter().cloned());
                Ok(Vec::new())
            };
            let mut remaining = 100;
            let inspection = inspect_path_with(&root, 8, far_deadline(), &mut remaining, &query);

            let PathInspectionOutcome::Inspected {
                processes,
                directory_in_use,
                incomplete,
            } = inspection.outcome
            else {
                panic!("expected inspected outcome");
            };
            assert!(processes.is_empty());
            assert!(!directory_in_use);
            assert!(incomplete.is_none());
            let files = queried.lock().clone();
            assert_eq!(files.len(), 2);
            assert!(files.iter().any(|path| path.ends_with("app.exe")));
            assert!(files.iter().any(|path| path.ends_with("config.ini")));
            assert!(
                files
                    .iter()
                    .all(|path| { path.file_name().is_none_or(|name| name != "secret.txt") })
            );
            assert!(status.success() || !link.exists());
        }

        #[test]
        fn enforces_entry_depth_time_and_missing_paths() {
            let dir = tempdir().expect("temp dir");
            let root = dir.path().join("Contoso");
            fs::create_dir_all(root.join("nested")).expect("fixture dirs");
            fs::write(root.join("one.txt"), b"1").expect("fixture");
            fs::write(root.join("nested").join("two.txt"), b"2").expect("fixture");

            let query = |_: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> { Ok(Vec::new()) };
            let mut remaining = 100;
            let shallow = inspect_path_with(&root, 0, far_deadline(), &mut remaining, &query);
            assert_eq!(
                shallow.outcome,
                PathInspectionOutcome::Failed {
                    reason: OccupancyUnknownReason::TooDeep,
                }
            );

            let mut remaining = 1;
            let limited = inspect_path_with(&root, 8, far_deadline(), &mut remaining, &query);
            assert_eq!(
                limited.outcome,
                PathInspectionOutcome::Failed {
                    reason: OccupancyUnknownReason::TooManyEntries,
                }
            );
            assert_eq!(remaining, 0);

            let mut remaining = 100;
            let expired = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .expect("past instant");
            let timed_out = inspect_path_with(&root, 8, expired, &mut remaining, &query);
            assert_eq!(
                timed_out.outcome,
                PathInspectionOutcome::Failed {
                    reason: OccupancyUnknownReason::TimedOut,
                }
            );

            let missing = dir.path().join("Missing");
            let outcome = inspect_path_with(&missing, 8, far_deadline(), &mut remaining, &query);
            assert_eq!(outcome.outcome, PathInspectionOutcome::Missing);
        }

        #[test]
        fn directory_handle_probe_detects_an_open_directory_handle() {
            let dir = tempdir().expect("temp dir");
            let root = dir.path().join("Contoso");
            fs::create_dir_all(&root).expect("fixture dir");
            let held = fs::OpenOptions::new()
                .access_mode(FILE_LIST_DIRECTORY.0)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(&root)
                .expect("open directory handle");

            let query = |_: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> { Ok(Vec::new()) };
            let mut remaining = 100;
            let inspection = inspect_path_with(&root, 8, far_deadline(), &mut remaining, &query);
            assert_eq!(
                inspection.outcome,
                PathInspectionOutcome::Inspected {
                    processes: Vec::new(),
                    directory_in_use: true,
                    incomplete: None,
                }
            );

            drop(held);
            let mut remaining = 100;
            let released = inspect_path_with(&root, 8, far_deadline(), &mut remaining, &query);
            assert_eq!(
                released.outcome,
                PathInspectionOutcome::Inspected {
                    processes: Vec::new(),
                    directory_in_use: false,
                    incomplete: None,
                }
            );
        }

        #[test]
        fn rejects_reparse_point_roots_and_files_are_reported_occupied() {
            let dir = tempdir().expect("temp dir");
            let target = dir.path().join("Target");
            fs::create_dir_all(&target).expect("target dir");
            let link = dir.path().join("Link");
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run mklink");
            let query = |_: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> { Ok(Vec::new()) };
            let mut remaining = 100;
            let file = dir.path().join("Contoso.exe");
            fs::write(&file, b"binary").expect("fixture file");

            let owner = OccupyingProcess {
                process_id: 42,
                start_time_ticks: 123,
                app_name: "Contoso".to_string(),
                service_name: None,
                kind: OccupierKind::MainWindow,
                restartable: true,
            };
            let owner_clone = owner.clone();
            let occupied = inspect_path_with(
                &file,
                8,
                far_deadline(),
                &mut remaining,
                &|_: &[PathBuf]| Ok(vec![owner_clone.clone()]),
            );
            assert_eq!(
                occupied.outcome,
                PathInspectionOutcome::Inspected {
                    processes: vec![owner],
                    directory_in_use: false,
                    incomplete: None,
                }
            );

            if status.success() {
                let mut remaining = 100;
                let reparse = inspect_path_with(&link, 8, far_deadline(), &mut remaining, &query);
                assert_eq!(
                    reparse.outcome,
                    PathInspectionOutcome::Failed {
                        reason: OccupancyUnknownReason::ReparsePoint,
                    }
                );
            }
        }

        #[test]
        fn query_split_isolates_failures_and_keeps_found_processes() {
            let files = vec![
                PathBuf::from(r"C:\Contoso\a.dll"),
                PathBuf::from(r"C:\Contoso\bad.dll"),
                PathBuf::from(r"C:\Contoso\held.exe"),
                PathBuf::from(r"C:\Contoso\z.dll"),
            ];
            let owner = OccupyingProcess {
                process_id: 7,
                start_time_ticks: 11,
                app_name: "Contoso".to_string(),
                service_name: None,
                kind: OccupierKind::MainWindow,
                restartable: false,
            };
            let owner_clone = owner.clone();
            let query = |chunk: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> {
                if chunk.iter().any(|path| path.ends_with("bad.dll")) {
                    return Err(ERROR_ACCESS_DENIED.0);
                }
                if chunk.iter().any(|path| path.ends_with("held.exe")) {
                    return Ok(vec![owner_clone.clone()]);
                }
                Ok(Vec::new())
            };
            let mut result = QueryResult::default();
            query_files_with(&files, far_deadline(), &query, &mut result);

            assert_eq!(result.processes, vec![owner]);
            assert_eq!(
                result.incomplete,
                Some(OccupancyUnknownReason::AccessDenied)
            );

            let mut single = QueryResult::default();
            let failing = |_: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> { Err(87) };
            query_files_with(&files[..1], far_deadline(), &failing, &mut single);
            assert_eq!(
                single.incomplete,
                Some(OccupancyUnknownReason::QueryFailed { code: 87 })
            );
        }

        #[test]
        fn query_deadline_skips_calling_the_restart_manager() {
            let calls = Cell::new(0);
            let query = |_: &[PathBuf]| -> Result<Vec<OccupyingProcess>, u32> {
                calls.set(calls.get() + 1);
                Ok(Vec::new())
            };
            let expired = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .expect("past instant");
            let mut result = QueryResult::default();
            query_files_with(
                &[PathBuf::from(r"C:\Contoso\a.dll")],
                expired,
                &query,
                &mut result,
            );

            assert_eq!(calls.get(), 0);
            assert!(result.processes.is_empty());
            assert_eq!(result.incomplete, Some(OccupancyUnknownReason::TimedOut));
        }

        #[test]
        fn maps_restart_manager_process_info() {
            let info = fake_info(
                1234,
                0x0000_0001_0000_0002,
                " Contoso Editor ",
                " ContosoSvc ",
                RmService,
                true,
            );
            let process = process_from_info(&info);

            assert_eq!(process.process_id, 1234);
            assert_eq!(process.start_time_ticks, 0x0000_0001_0000_0002);
            assert_eq!(process.app_name, "Contoso Editor");
            assert_eq!(process.service_name.as_deref(), Some("ContosoSvc"));
            assert_eq!(process.kind, OccupierKind::Service);
            assert!(process.restartable);

            let empty_service = process_from_info(&fake_info(1, 0, "App", "", RmMainWindow, false));
            assert_eq!(empty_service.service_name, None);
            assert_eq!(empty_service.kind, OccupierKind::MainWindow);

            for (kind, expected) in [
                (RmOtherWindow, OccupierKind::OtherWindow),
                (RmExplorer, OccupierKind::Explorer),
                (RmConsole, OccupierKind::Console),
                (RmCritical, OccupierKind::Critical),
                (RmUnknownApp, OccupierKind::Other),
            ] {
                assert_eq!(occupier_kind(kind), expected);
            }
        }

        #[test]
        #[ignore = "uses the real Windows Restart Manager; run only with UNIS_DISPOSABLE_MACHINE=1"]
        fn queries_real_restart_manager_for_idle_temp_file() {
            let dir = tempdir().expect("temp dir");
            let file = dir.path().join("Contoso.txt");
            fs::write(&file, b"fixture").expect("fixture file");

            let inspections = WindowsOccupancyChecker::with_limits(OccupancyLimits::default())
                .inspect(std::slice::from_ref(&file));

            assert_eq!(inspections.len(), 1);
            assert_eq!(inspections[0].path, file);
            assert_eq!(
                inspections[0].outcome,
                PathInspectionOutcome::Inspected {
                    processes: Vec::new(),
                    directory_in_use: false,
                    incomplete: None,
                }
            );
        }
    }
}
