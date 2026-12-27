//! Read-only discovery for global and name-based leftover scans.

use std::path::Path;

use unis_core::{
    DiscoveredScheduledTask, DiscoveredShortcut, RegistryKeyRef, RegistryScanCandidate,
    extract_task_exec_commands,
};

use crate::PlatformError;

/// Progress reported while bounded read-only registry discovery runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryDiscoveryProgress {
    pub completed_sections: usize,
    pub total_sections: usize,
    pub candidates_found: usize,
}

/// Observer polled and notified while leftover locations are discovered.
pub trait LeftoverDiscoveryObserver {
    fn registry_progress(&mut self, _progress: RegistryDiscoveryProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by callers that do not need progress or cancellation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopLeftoverDiscoveryObserver;

impl LeftoverDiscoveryObserver for NoopLeftoverDiscoveryObserver {}

/// Discovers candidate leftovers under locations chosen by the application layer.
pub trait LeftoverLocationDiscovery {
    fn child_directories(&self, root: &Path) -> Result<Vec<String>, PlatformError>;

    fn registry_subkey_names(&self, _key: &RegistryKeyRef) -> Result<Vec<String>, PlatformError> {
        Ok(Vec::new())
    }

    fn registry_candidates(
        &self,
        _terms: &[String],
    ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
        Ok(Vec::new())
    }

    fn child_directories_observed(
        &self,
        root: &Path,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let _ = observer;
        self.child_directories(root)
    }

    fn registry_subkey_names_observed(
        &self,
        key: &RegistryKeyRef,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let _ = observer;
        self.registry_subkey_names(key)
    }

    fn registry_candidates_observed(
        &self,
        terms: &[String],
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
        let _ = observer;
        self.registry_candidates(terms)
    }

    fn shortcuts_observed(
        &self,
        _root: &Path,
        _observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<DiscoveredShortcut>, PlatformError> {
        Ok(Vec::new())
    }

    fn scheduled_tasks_observed(
        &self,
        _tasks_root: &Path,
        _observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<DiscoveredScheduledTask>, PlatformError> {
        Ok(Vec::new())
    }
}

/// Filesystem- and registry-backed discovery used by leftover scans.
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
        self.child_directories_observed(root, &mut NoopLeftoverDiscoveryObserver)
    }

    fn registry_subkey_names(&self, key: &RegistryKeyRef) -> Result<Vec<String>, PlatformError> {
        registry_scan::subkey_names(key, &mut NoopLeftoverDiscoveryObserver)
    }

    fn registry_candidates(
        &self,
        terms: &[String],
    ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
        registry_scan::candidates(terms, &mut NoopLeftoverDiscoveryObserver)
    }

    fn child_directories_observed(
        &self,
        root: &Path,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        const MAX_CHILD_DIRECTORIES: usize = 4_096;
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        let root_meta = match std::fs::symlink_metadata(root) {
            Ok(meta) => meta,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(_) => return Err(PlatformError::LeftoverDiscoveryIo),
        };
        if !root_meta.is_dir() || is_reparse_point(&root_meta) {
            return Ok(Vec::new());
        }
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(_) => return Err(PlatformError::LeftoverDiscoveryIo),
        };
        let mut names = Vec::new();
        for entry in entries {
            if observer.should_cancel() {
                return Err(PlatformError::ScanCancelled);
            }
            let Ok(entry) = entry else {
                continue;
            };
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !meta.is_dir() || is_reparse_point(&meta) {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            names.push(name);
            if names.len() >= MAX_CHILD_DIRECTORIES {
                break;
            }
        }
        names.sort_by_cached_key(|name| name.to_lowercase());
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        Ok(names)
    }

    fn registry_subkey_names_observed(
        &self,
        key: &RegistryKeyRef,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        registry_scan::subkey_names(key, observer)
    }

    fn registry_candidates_observed(
        &self,
        terms: &[String],
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
        registry_scan::candidates(terms, observer)
    }

    fn shortcuts_observed(
        &self,
        root: &Path,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<DiscoveredShortcut>, PlatformError> {
        crate::shortcut::discover_shortcuts_observed(root, observer)
    }

    fn scheduled_tasks_observed(
        &self,
        tasks_root: &Path,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<DiscoveredScheduledTask>, PlatformError> {
        discover_scheduled_tasks_observed(tasks_root, observer)
    }
}

#[cfg(windows)]
fn discover_scheduled_tasks_observed(
    tasks_root: &Path,
    observer: &mut dyn LeftoverDiscoveryObserver,
) -> Result<Vec<DiscoveredScheduledTask>, PlatformError> {
    const MAX_TASK_SUBDIRS: usize = 256;
    const MAX_TASKS_TOTAL: usize = 512;
    const MAX_TASK_XML_BYTES: u64 = 64 * 1024;

    if observer.should_cancel() {
        return Err(PlatformError::ScanCancelled);
    }
    let root_meta = match std::fs::symlink_metadata(tasks_root) {
        Ok(meta) => meta,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(_) => return Err(PlatformError::LeftoverDiscoveryIo),
    };
    if !root_meta.is_dir() || is_reparse_point(&root_meta) {
        return Ok(Vec::new());
    }

    let mut tasks = Vec::new();
    let mut subdirs: Vec<(std::path::PathBuf, String)> = Vec::new();
    let entries = match std::fs::read_dir(tasks_root) {
        Ok(entries) => entries,
        Err(_) => return Ok(Vec::new()),
    };

    for entry in entries {
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        if tasks.len() >= MAX_TASKS_TOTAL {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.eq_ignore_ascii_case("microsoft") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_point(&meta) {
            continue;
        }
        if meta.is_dir() {
            if subdirs.len() < MAX_TASK_SUBDIRS {
                subdirs.push((path, name));
            }
            continue;
        }
        if meta.is_file() {
            let actions = read_task_actions(&path, meta.len(), MAX_TASK_XML_BYTES);
            tasks.push(DiscoveredScheduledTask {
                task_path: path,
                relative_name: name,
                actions,
            });
        }
    }

    for (subdir, container_name) in subdirs {
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        if tasks.len() >= MAX_TASKS_TOTAL {
            break;
        }
        let Ok(children) = std::fs::read_dir(&subdir) else {
            continue;
        };
        for child in children {
            if observer.should_cancel() {
                return Err(PlatformError::ScanCancelled);
            }
            if tasks.len() >= MAX_TASKS_TOTAL {
                break;
            }
            let Ok(child) = child else {
                continue;
            };
            let Some(child_name) = child.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let child_path = child.path();
            let Ok(meta) = std::fs::symlink_metadata(&child_path) else {
                continue;
            };
            if !meta.is_file() || is_reparse_point(&meta) {
                continue;
            }
            let actions = read_task_actions(&child_path, meta.len(), MAX_TASK_XML_BYTES);
            tasks.push(DiscoveredScheduledTask {
                task_path: child_path,
                relative_name: format!(r"{container_name}\{child_name}"),
                actions,
            });
        }
    }

    tasks.sort_by_cached_key(|task| task.relative_name.to_lowercase());
    Ok(tasks)
}

#[cfg(windows)]
fn read_task_actions(
    path: &Path,
    file_len: u64,
    max_bytes: u64,
) -> Vec<unis_core::ParsedTaskAction> {
    if file_len == 0 || file_len > max_bytes {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    extract_task_exec_commands(&bytes)
}

#[cfg(not(windows))]
impl LeftoverLocationDiscovery for WindowsLeftoverLocationDiscovery {
    fn child_directories(&self, _root: &Path) -> Result<Vec<String>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(windows)]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
mod registry_scan {
    use std::collections::HashSet;

    use unis_core::{RegistryHive, RegistryKeyRef, RegistryScanCandidate, RegistryView};
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
        ERROR_SUCCESS, WIN32_ERROR,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
        REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW,
        RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{LeftoverDiscoveryObserver, RegistryDiscoveryProgress};
    use crate::PlatformError;
    use crate::registry::UNINSTALL_KEY_PATH;

    const KEY_NAME_CHARS: usize = 256;
    const MAX_VALUE_NAME_CHARS: usize = 16_384;
    const MAX_VALUE_BYTES: u32 = 64 * 1024;
    const MAX_TERMS: usize = 2048;
    const MAX_CLASS_KEYS: usize = 8_000;
    const MAX_COM_KEYS: usize = 40_000;
    const MAX_VALUES_PER_KEY: usize = 4_096;
    const REGISTRY_DISCOVERY_SECTIONS: usize = 6;

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful RegOpenKeyExW call and
            // is not used again after this drop.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    #[derive(Default)]
    struct Collector {
        items: Vec<RegistryScanCandidate>,
        seen: HashSet<String>,
    }

    impl Collector {
        fn push_key(&mut self, key: RegistryKeyRef) {
            let Some(id) = key.key_id() else {
                return;
            };
            if self.seen.insert(format!("key:{id}")) {
                self.items.push(RegistryScanCandidate {
                    key,
                    value_name: None,
                });
            }
        }

        fn push_value(&mut self, key: RegistryKeyRef, value_name: String) {
            let Some(id) = key.value_id(&value_name) else {
                return;
            };
            if self.seen.insert(format!("value:{id}")) {
                self.items.push(RegistryScanCandidate {
                    key,
                    value_name: Some(value_name),
                });
            }
        }

        fn finish(mut self) -> Vec<RegistryScanCandidate> {
            self.items.sort_by_cached_key(|candidate| {
                (
                    candidate.key.hive,
                    candidate.key.view,
                    candidate.key.path.to_lowercase(),
                    candidate
                        .value_name
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase(),
                )
            });
            self.items
        }
    }

    fn check_cancel(observer: &dyn LeftoverDiscoveryObserver) -> Result<(), PlatformError> {
        if observer.should_cancel() {
            Err(PlatformError::ScanCancelled)
        } else {
            Ok(())
        }
    }

    type RegistryCollector = fn(
        &[String],
        &mut Collector,
        &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError>;

    pub fn subkey_names(
        key: &RegistryKeyRef,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let Some(opened) = open_key(key)? else {
            return Ok(Vec::new());
        };
        let mut names = enumerate_subkeys(&opened, &key.path, observer)?;
        names.sort_by_cached_key(|name| name.to_lowercase());
        Ok(names)
    }

    pub fn candidates(
        terms: &[String],
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<RegistryScanCandidate>, PlatformError> {
        let terms = normalize_terms(terms);
        if terms.is_empty() {
            observer.registry_progress(RegistryDiscoveryProgress {
                completed_sections: REGISTRY_DISCOVERY_SECTIONS,
                total_sections: REGISTRY_DISCOVERY_SECTIONS,
                candidates_found: 0,
            });
            return Ok(Vec::new());
        }
        let mut out = Collector::default();
        let collectors: [RegistryCollector; REGISTRY_DISCOVERY_SECTIONS] = [
            collect_uninstall,
            collect_services,
            collect_startup,
            collect_applications,
            collect_file_classes,
            collect_com,
        ];
        for (index, collect) in collectors.into_iter().enumerate() {
            check_cancel(observer)?;
            collect(&terms, &mut out, observer)?;
            observer.registry_progress(RegistryDiscoveryProgress {
                completed_sections: index + 1,
                total_sections: REGISTRY_DISCOVERY_SECTIONS,
                candidates_found: out.items.len(),
            });
        }
        Ok(out.finish())
    }

    fn normalize_terms(terms: &[String]) -> Vec<String> {
        let mut normalized = Vec::new();
        for raw in terms.iter().take(MAX_TERMS) {
            let term = raw.trim().replace('/', "\\").to_lowercase();
            if term.len() >= 2 && !normalized.contains(&term) {
                normalized.push(term);
            }
        }
        normalized
    }

    fn matches_term(text: &str, terms: &[String]) -> bool {
        let normalized = text.replace('/', "\\").to_lowercase();
        terms.iter().any(|term| normalized.contains(term))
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

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn registry_error(key: &str, code: WIN32_ERROR) -> PlatformError {
        PlatformError::Registry {
            key: key.to_string(),
            code: code.0,
        }
    }

    fn open_key(key: &RegistryKeyRef) -> Result<Option<OwnedKey>, PlatformError> {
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
        if code == ERROR_SUCCESS {
            Ok(Some(OwnedKey(handle)))
        } else if matches!(
            code,
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_ACCESS_DENIED
        ) {
            Ok(None)
        } else {
            Err(registry_error(&key.path, code))
        }
    }

    fn open_child(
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
        if code == ERROR_SUCCESS {
            Ok(OwnedKey(handle))
        } else {
            Err(registry_error(key_label, code))
        }
    }

    fn enumerate_subkeys(
        key: &OwnedKey,
        key_label: &str,
        observer: &mut dyn LeftoverDiscoveryObserver,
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
                names.push(String::from_utf16_lossy(&buffer[..length as usize]));
                index += 1;
            } else if code == ERROR_NO_MORE_ITEMS {
                break;
            } else {
                return Err(registry_error(key_label, code));
            }
        }
        Ok(names)
    }

    fn enumerate_value_names(
        key: &OwnedKey,
        key_label: &str,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<String>, PlatformError> {
        let mut names = Vec::new();
        let mut buffer = vec![0u16; 1024];
        let mut index = 0u32;
        while names.len() < MAX_VALUES_PER_KEY {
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
                names.push(String::from_utf16_lossy(&buffer[..length as usize]));
                index += 1;
            } else if code == windows::Win32::Foundation::ERROR_MORE_DATA {
                let required = length as usize + 1;
                if required > MAX_VALUE_NAME_CHARS || required <= buffer.len() {
                    break;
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

    fn read_string(key: &OwnedKey, name: &str) -> Option<String> {
        let name = wide(name);
        let mut value_type = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        // SAFETY: `name` is NUL-terminated and the output pointers are valid; a
        // null data pointer asks the API for the required size.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut value_type),
                None,
                Some(&raw mut size),
            )
        };
        if code != ERROR_SUCCESS || size > MAX_VALUE_BYTES {
            return None;
        }
        if size == 0 {
            return Some(String::new());
        }
        let mut data = vec![0u8; size as usize];
        let mut actual = size;
        // SAFETY: `data` has `actual` writable bytes and the value name is
        // NUL-terminated.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                Some(&raw mut value_type),
                Some(data.as_mut_ptr()),
                Some(&mut actual),
            )
        };
        if code != ERROR_SUCCESS {
            return None;
        }
        data.truncate((actual as usize).min(data.len()));
        if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }

    fn collect_uninstall(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        for (hive, view) in [
            (RegistryHive::LocalMachine, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry32),
            (RegistryHive::CurrentUser, RegistryView::Registry64),
        ] {
            check_cancel(observer)?;
            let Some(root) = open_key(&RegistryKeyRef::new(hive, view, UNINSTALL_KEY_PATH))? else {
                continue;
            };
            for name in enumerate_subkeys(&root, UNINSTALL_KEY_PATH, observer)? {
                check_cancel(observer)?;
                let Some(child) = open_child(&root, &name, UNINSTALL_KEY_PATH).ok() else {
                    continue;
                };
                let matched = matches_term(&name, terms)
                    || [
                        "DisplayName",
                        "Publisher",
                        "InstallLocation",
                        "UninstallString",
                    ]
                    .iter()
                    .filter_map(|value| read_string(&child, value))
                    .any(|value| matches_term(&value, terms));
                if matched {
                    out.push_key(RegistryKeyRef::new(
                        hive,
                        view,
                        format!(r"{UNINSTALL_KEY_PATH}\{name}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn collect_services(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        let path = r"SYSTEM\CurrentControlSet\Services";
        let key = RegistryKeyRef::new(RegistryHive::LocalMachine, RegistryView::Registry64, path);
        check_cancel(observer)?;
        let Some(root) = open_key(&key)? else {
            return Ok(());
        };
        for name in enumerate_subkeys(&root, path, observer)? {
            check_cancel(observer)?;
            let Some(child) = open_child(&root, &name, path).ok() else {
                continue;
            };
            let mut matched = matches_term(&name, terms)
                || read_string(&child, "ImagePath")
                    .is_some_and(|value| matches_term(&value, terms));
            if !matched && let Ok(parameters) = open_child(&child, "Parameters", path) {
                matched = read_string(&parameters, "ServiceDll")
                    .is_some_and(|value| matches_term(&value, terms));
            }
            if matched {
                out.push_key(RegistryKeyRef::new(
                    RegistryHive::LocalMachine,
                    RegistryView::Registry64,
                    format!(r"{path}\{name}"),
                ));
            }
        }
        Ok(())
    }

    fn collect_startup(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        for (hive, view) in [
            (RegistryHive::CurrentUser, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry32),
        ] {
            for key_name in ["Run", "RunOnce"] {
                let path = format!(r"Software\Microsoft\Windows\CurrentVersion\{key_name}");
                let key = RegistryKeyRef::new(hive, view, path.clone());
                check_cancel(observer)?;
                let Some(root) = open_key(&key)? else {
                    continue;
                };
                for value_name in enumerate_value_names(&root, &path, observer)? {
                    check_cancel(observer)?;
                    if value_name.is_empty() {
                        continue;
                    }
                    let matched = matches_term(&value_name, terms)
                        || read_string(&root, &value_name)
                            .is_some_and(|value| matches_term(&value, terms));
                    if matched {
                        out.push_value(key.clone(), value_name);
                    }
                }
            }
        }
        Ok(())
    }

    fn collect_applications(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        let path = r"Software\Classes\Applications";
        for (hive, view) in [
            (RegistryHive::CurrentUser, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry32),
        ] {
            let key = RegistryKeyRef::new(hive, view, path);
            check_cancel(observer)?;
            let Some(root) = open_key(&key)? else {
                continue;
            };
            for name in enumerate_subkeys(&root, path, observer)? {
                check_cancel(observer)?;
                let Some(child) = open_child(&root, &name, path).ok() else {
                    continue;
                };
                let mut matched = matches_term(&name, terms)
                    || read_string(&child, "").is_some_and(|value| matches_term(&value, terms));
                if !matched
                    && let Ok(shell) = open_child(&child, "shell", path)
                    && let Ok(open) = open_child(&shell, "open", path)
                    && let Ok(command) = open_child(&open, "command", path)
                {
                    matched =
                        read_string(&command, "").is_some_and(|value| matches_term(&value, terms));
                }
                if matched {
                    out.push_key(RegistryKeyRef::new(hive, view, format!(r"{path}\{name}")));
                }
            }
        }
        Ok(())
    }

    fn collect_file_classes(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        for (hive, view) in [
            (RegistryHive::CurrentUser, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry32),
        ] {
            check_cancel(observer)?;
            let root_path = r"Software\Classes";
            let root_ref = RegistryKeyRef::new(hive, view, root_path);
            let Some(root) = open_key(&root_ref)? else {
                continue;
            };
            let names = enumerate_subkeys(&root, root_path, observer)?;
            let mut progids = Vec::new();
            for name in names.into_iter().take(MAX_CLASS_KEYS) {
                check_cancel(observer)?;
                let lower = name.to_lowercase();
                if matches!(
                    lower.as_str(),
                    "clsid"
                        | "interface"
                        | "appid"
                        | "typelib"
                        | "applications"
                        | "wow6432node"
                        | "policies"
                ) {
                    continue;
                }
                if name.starts_with('.') {
                    if let Ok(key) = open_child(&root, &name, root_path)
                        && let Some(progid) = read_string(&key, "")
                    {
                        let progid = progid.trim();
                        if !progid.is_empty()
                            && !progid.contains(['\\', '/', '\0'])
                            && !progids
                                .iter()
                                .any(|existing: &String| existing.eq_ignore_ascii_case(progid))
                        {
                            progids.push(progid.to_string());
                        }
                    }
                    continue;
                }
                if matches_term(&name, terms) {
                    out.push_key(RegistryKeyRef::new(
                        hive,
                        view,
                        format!(r"{root_path}\{name}"),
                    ));
                }
            }
            for progid in progids {
                check_cancel(observer)?;
                let class = RegistryKeyRef::new(hive, view, format!(r"{root_path}\{progid}"));
                let Some(class_key) = open_key(&class)? else {
                    continue;
                };
                let mut matched = matches_term(&progid, terms);
                if !matched
                    && let Ok(shell) = open_child(&class_key, "shell", root_path)
                    && let Ok(open) = open_child(&shell, "open", root_path)
                    && let Ok(command) = open_child(&open, "command", root_path)
                {
                    matched =
                        read_string(&command, "").is_some_and(|value| matches_term(&value, terms));
                }
                if matched {
                    out.push_key(class);
                }
            }
        }
        Ok(())
    }

    fn collect_com(
        terms: &[String],
        out: &mut Collector,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        let mut inspected = 0usize;
        for (hive, view) in [
            (RegistryHive::CurrentUser, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry64),
            (RegistryHive::LocalMachine, RegistryView::Registry32),
        ] {
            for kind in ["CLSID", "AppID"] {
                check_cancel(observer)?;
                let root_path = format!(r"Software\Classes\{kind}");
                let root_ref = RegistryKeyRef::new(hive, view, root_path.clone());
                let Some(root) = open_key(&root_ref)? else {
                    continue;
                };
                for name in enumerate_subkeys(&root, &root_path, observer)? {
                    check_cancel(observer)?;
                    if inspected >= MAX_COM_KEYS {
                        return Ok(());
                    }
                    inspected += 1;
                    let Some(child) = open_child(&root, &name, &root_path).ok() else {
                        continue;
                    };
                    let mut matched = matches_term(&name, terms)
                        || read_string(&child, "").is_some_and(|value| matches_term(&value, terms))
                        || read_string(&child, "LocalService")
                            .is_some_and(|value| matches_term(&value, terms));
                    if !matched {
                        for server in ["InprocServer32", "LocalServer32"] {
                            check_cancel(observer)?;
                            if let Ok(server_key) = open_child(&child, server, &root_path)
                                && read_string(&server_key, "")
                                    .is_some_and(|value| matches_term(&value, terms))
                            {
                                matched = true;
                                break;
                            }
                        }
                    }
                    if matched {
                        out.push_key(RegistryKeyRef::new(
                            hive,
                            view,
                            format!(r"{root_path}\{name}"),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn normalizes_and_matches_terms_case_insensitively() {
            let terms = normalize_terms(&[
                "OldApp".to_string(),
                "C:/Program Files/OldApp".to_string(),
                "x".to_string(),
            ]);
            assert_eq!(
                terms,
                vec!["oldapp".to_string(), r"c:\program files\oldapp".to_string()]
            );
            assert!(matches_term(r"C:\Program Files\OldApp\service.exe", &terms));
            assert!(!matches_term(r"C:\Program Files\Other\app.exe", &terms));
        }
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

    struct CancelDiscoveryObserver;

    impl LeftoverDiscoveryObserver for CancelDiscoveryObserver {
        fn should_cancel(&self) -> bool {
            true
        }
    }

    #[test]
    fn observed_child_directory_listing_honours_cancellation() {
        let temp = tempdir().expect("temp dir");
        fs::create_dir(temp.path().join("Contoso")).expect("create child");
        let discovery = WindowsLeftoverLocationDiscovery::new();
        let error = discovery
            .child_directories_observed(temp.path(), &mut CancelDiscoveryObserver)
            .expect_err("cancelled discovery");
        assert_eq!(error, PlatformError::ScanCancelled);
    }

    #[test]
    fn skips_directory_junctions_and_reparse_roots() {
        use std::process::{Command, Stdio};

        let temp = tempdir().expect("temp dir");
        let root = temp.path().join("root");
        let outside = temp.path().join("outside");
        fs::create_dir_all(root.join("RealDir")).expect("create RealDir");
        fs::create_dir_all(outside.join("InsideOutside")).expect("create outside");
        let junction = root.join("LinkedDir");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run mklink");
        if !status.success() {
            return;
        }

        let discovery = WindowsLeftoverLocationDiscovery::new();
        let names = discovery.child_directories(&root).expect("list root");
        assert_eq!(names, vec!["RealDir".to_string()]);
        let through_junction = discovery
            .child_directories(&junction)
            .expect("reparse root must be skipped");
        assert!(through_junction.is_empty());
    }

    #[test]
    fn discovers_two_level_scheduled_tasks_skipping_microsoft_and_oversized_xml() {
        let temp = tempdir().expect("temp dir");
        let tasks_root = temp.path().join("Tasks");
        fs::create_dir_all(tasks_root.join("Microsoft").join("Windows")).expect("ms dir");
        fs::create_dir_all(tasks_root.join("ContosoCorp")).expect("vendor dir");

        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task><Actions><Exec><Command>C:\Program Files\Contoso\updater.exe</Command></Exec></Actions></Task>"#;
        let mut utf16 = vec![0xFF, 0xFE];
        for u in xml.encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(tasks_root.join("ContosoCorp").join("AutoUpdate"), &utf16).expect("write task");
        fs::write(
            tasks_root.join("Microsoft").join("Windows").join("BuiltIn"),
            &utf16,
        )
        .expect("write ms task");
        fs::write(tasks_root.join("OversizedTask"), vec![b' '; 70_000]).expect("write big task");

        let discovery = WindowsLeftoverLocationDiscovery::new();
        let discovered = discovery
            .scheduled_tasks_observed(&tasks_root, &mut NoopLeftoverDiscoveryObserver)
            .expect("discover tasks");

        assert!(
            discovered
                .iter()
                .all(|t| !t.relative_name.to_lowercase().starts_with("microsoft"))
        );
        let contoso = discovered
            .iter()
            .find(|t| t.relative_name == r"ContosoCorp\AutoUpdate")
            .expect("contoso task");
        assert_eq!(contoso.actions.len(), 1);
        assert_eq!(
            contoso.actions[0].command,
            r"C:\Program Files\Contoso\updater.exe"
        );
        let oversized = discovered
            .iter()
            .find(|t| t.relative_name == "OversizedTask")
            .expect("oversized task recorded without XML parse");
        assert!(oversized.actions.is_empty());
    }
}
