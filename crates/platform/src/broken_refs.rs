//! Windows 404 broken-reference scanner (dead user PATH entries, Shell context verbs,
//! custom URL protocol handlers, and optional Windows Firewall rules) with fixed-volume
//! verification and JSON quarantine snapshot backup/restore.

use std::fs;
use std::path::{Path, PathBuf};

use unis_core::{
    BrokenRefBackupSnapshot, BrokenRefCandidate, BrokenRefKind, BrokenRefObservation,
    BrokenRefSweepReport, VolumeDisposition, evaluate_broken_ref_candidates,
    expand_environment_variables, extract_command_executable, has_unresolved_environment_reference,
    parse_firewall_rule_app_path,
};

use crate::{PlatformError, unix_now};

const DRIVE_FIXED: u32 = 3;

/// Stage reported while a broken-reference sweep runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokenRefScanPhase {
    UserPath,
    ShellVerbs,
    UrlProtocols,
    FirewallRules,
    Verifying,
}

/// Progress reported while a broken-reference sweep runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenRefScanProgress {
    pub phase: BrokenRefScanPhase,
    pub phase_index: usize,
    pub phase_count: usize,
    pub entries_checked: usize,
    pub candidates_found: usize,
}

impl Default for BrokenRefScanProgress {
    fn default() -> Self {
        Self {
            phase: BrokenRefScanPhase::UserPath,
            phase_index: 0,
            phase_count: 1,
            entries_checked: 0,
            candidates_found: 0,
        }
    }
}

/// Observer polled and notified while a broken-reference sweep runs.
pub trait BrokenRefScanObserver {
    fn progress(&mut self, _progress: BrokenRefScanProgress) {}

    fn should_cancel(&self) -> bool {
        false
    }
}

/// Observer used by callers that do not need progress or cancellation.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopBrokenRefScanObserver;

impl BrokenRefScanObserver for NoopBrokenRefScanObserver {}

/// Classify whether `path` resides on a fixed local drive (`DRIVE_FIXED`) or a
/// removable/network/UNC/offline volume.
pub fn classify_volume_disposition(path: &str) -> VolumeDisposition {
    let trimmed = path.trim();
    if trimmed.starts_with(r"\\") {
        return VolumeDisposition::RemovableOrOffline;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return VolumeDisposition::RemovableOrOffline;
    }
    let root = format!("{}:\\", bytes[0] as char);
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        use windows::core::PCWSTR;

        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: Passing a valid null-terminated drive root path ("C:\\") to GetDriveTypeW.
        let kind = unsafe { GetDriveTypeW(PCWSTR::from_raw(wide.as_ptr())) };
        if kind == DRIVE_FIXED {
            VolumeDisposition::FixedLocal
        } else {
            VolumeDisposition::RemovableOrOffline
        }
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        VolumeDisposition::FixedLocal
    }
}

/// Scan the current PC read-only for dead `PATH`, Shell context-menu verb, URL protocol,
/// and (when `include_firewall` is true) Windows Firewall executable references.
pub fn scan_broken_references(
    include_firewall: bool,
    skip_offline_drives: bool,
) -> BrokenRefSweepReport {
    scan_broken_references_observed(
        include_firewall,
        skip_offline_drives,
        &mut NoopBrokenRefScanObserver,
    )
    .unwrap_or_default()
}

/// Scan the current PC read-only while reporting phases and accepting cancellation.
pub fn scan_broken_references_observed(
    include_firewall: bool,
    skip_offline_drives: bool,
    observer: &mut dyn BrokenRefScanObserver,
) -> Result<BrokenRefSweepReport, PlatformError> {
    #[cfg(windows)]
    {
        let phase_count = if include_firewall { 5 } else { 4 };
        let mut observations = Vec::new();
        let mut reporter = BrokenRefScanReporter::new(observer, phase_count);

        reporter.enter(BrokenRefScanPhase::UserPath, 0)?;
        collect_user_path_observations(&mut observations, &mut reporter)?;
        reporter.finish_phase(BrokenRefScanPhase::UserPath, 0);

        reporter.enter(BrokenRefScanPhase::ShellVerbs, 1)?;
        collect_shell_verb_observations(&mut observations, &mut reporter)?;
        reporter.finish_phase(BrokenRefScanPhase::ShellVerbs, 1);

        reporter.enter(BrokenRefScanPhase::UrlProtocols, 2)?;
        collect_url_protocol_observations(&mut observations, &mut reporter)?;
        reporter.finish_phase(BrokenRefScanPhase::UrlProtocols, 2);

        if include_firewall {
            reporter.enter(BrokenRefScanPhase::FirewallRules, 3)?;
            collect_firewall_observations(&mut observations, &mut reporter)?;
            reporter.finish_phase(BrokenRefScanPhase::FirewallRules, 3);
        }

        let verifying_index = phase_count - 1;
        reporter.enter(BrokenRefScanPhase::Verifying, verifying_index)?;
        let report = evaluate_broken_ref_candidates(&observations, skip_offline_drives);
        reporter
            .set_candidates_found(report.broken.len() + report.skipped_offline_or_removable.len());
        reporter.finish_phase(BrokenRefScanPhase::Verifying, verifying_index);
        if reporter.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        Ok(report)
    }
    #[cfg(not(windows))]
    {
        let _ = (include_firewall, skip_offline_drives, observer);
        Ok(BrokenRefSweepReport::default())
    }
}

struct BrokenRefScanReporter<'a> {
    observer: &'a mut dyn BrokenRefScanObserver,
    phase_count: usize,
    entries_checked: usize,
    candidates_found: usize,
    last_reported: usize,
}

impl<'a> BrokenRefScanReporter<'a> {
    fn new(observer: &'a mut dyn BrokenRefScanObserver, phase_count: usize) -> Self {
        Self {
            observer,
            phase_count,
            entries_checked: 0,
            candidates_found: 0,
            last_reported: 0,
        }
    }

    fn report(&mut self, phase: BrokenRefScanPhase, phase_index: usize) {
        self.last_reported = self.entries_checked;
        self.observer.progress(BrokenRefScanProgress {
            phase,
            phase_index,
            phase_count: self.phase_count,
            entries_checked: self.entries_checked,
            candidates_found: self.candidates_found,
        });
    }

    fn enter(
        &mut self,
        phase: BrokenRefScanPhase,
        phase_index: usize,
    ) -> Result<(), PlatformError> {
        if self.observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        self.report(phase, phase_index);
        Ok(())
    }

    fn finish_phase(&mut self, phase: BrokenRefScanPhase, phase_index: usize) {
        self.report(phase, phase_index);
    }

    fn check_cancel(&self) -> Result<(), PlatformError> {
        if self.observer.should_cancel() {
            Err(PlatformError::ScanCancelled)
        } else {
            Ok(())
        }
    }

    fn record(
        &mut self,
        phase: BrokenRefScanPhase,
        phase_index: usize,
        missing: bool,
    ) -> Result<(), PlatformError> {
        self.entries_checked += 1;
        if missing {
            self.candidates_found += 1;
        }
        self.check_cancel()?;
        if self.entries_checked - self.last_reported >= 16 {
            self.report(phase, phase_index);
        }
        Ok(())
    }

    fn set_candidates_found(&mut self, found: usize) {
        self.candidates_found = found;
    }

    fn should_cancel(&self) -> bool {
        self.observer.should_cancel()
    }
}

/// Persist a quarantine snapshot of broken references before sweeping them.
pub fn save_broken_ref_backup(
    backup_root: &Path,
    items: &[BrokenRefCandidate],
) -> Result<BrokenRefBackupSnapshot, PlatformError> {
    let created_at = unix_now();
    let backup_id = format!("{created_at}-broken-refs");
    let dir = backup_root.join(&backup_id);
    fs::create_dir_all(&dir).map_err(|_| PlatformError::BackupIo)?;
    let snapshot = BrokenRefBackupSnapshot {
        schema_version: 1,
        backup_id,
        created_at,
        items: items.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|_| PlatformError::BackupIo)?;
    fs::write(dir.join("broken-refs-backup.json"), bytes).map_err(|_| PlatformError::BackupIo)?;
    Ok(snapshot)
}

/// Load a previously saved broken-reference quarantine snapshot.
pub fn load_broken_ref_backup(
    backup_root: &Path,
    backup_id: &str,
) -> Result<BrokenRefBackupSnapshot, PlatformError> {
    let path = backup_root.join(backup_id).join("broken-refs-backup.json");
    let bytes = fs::read(path).map_err(|_| PlatformError::BackupNotFound)?;
    serde_json::from_slice(&bytes).map_err(|_| PlatformError::BackupInvalidManifest)
}

#[cfg(windows)]
fn collect_user_path_observations(
    out: &mut Vec<BrokenRefObservation>,
    reporter: &mut BrokenRefScanReporter<'_>,
) -> Result<(), PlatformError> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    if let Some(raw_path) = read_reg_string(HKEY_CURRENT_USER, "Environment", "Path") {
        for (idx, entry) in raw_path.split(';').enumerate() {
            reporter.check_cancel()?;
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cleaned = trim_path_entry(trimmed);
            if cleaned.is_empty() {
                continue;
            }
            let expanded = expand_env(cleaned);
            let exists = Path::new(&expanded).exists();
            let missing = !exists && !has_unresolved_environment_reference(&expanded);
            out.push(BrokenRefObservation {
                id: format!("path:{idx}"),
                kind: BrokenRefKind::UserPathEntry,
                source_location: r"HKCU\Environment\Path".to_string(),
                raw_value: trimmed.to_string(),
                target_path: expanded.clone(),
                target_exists: exists,
                volume: classify_volume_disposition(&expanded),
            });
            reporter.record(BrokenRefScanPhase::UserPath, 0, missing)?;
        }
    }
    Ok(())
}

/// Strip matching quotes some installers write around a PATH entry.
fn trim_path_entry(entry: &str) -> &str {
    let trimmed = entry.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].trim()
    } else {
        trimmed
    }
}

#[cfg(windows)]
fn collect_shell_verb_observations(
    out: &mut Vec<BrokenRefObservation>,
    reporter: &mut BrokenRefScanReporter<'_>,
) -> Result<(), PlatformError> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    for base in [
        r"Software\Classes\*\shell",
        r"Software\Classes\Directory\shell",
        r"Software\Classes\Directory\Background\shell",
    ] {
        for verb in enum_subkeys(HKEY_CURRENT_USER, base, 256) {
            reporter.check_cancel()?;
            let cmd_subkey = format!(r"{base}\{verb}\command");
            if let Some(cmd) = read_reg_string(HKEY_CURRENT_USER, &cmd_subkey, "")
                && let Some(expanded) = extract_command_executable(&expand_env(&cmd))
            {
                let exists = Path::new(&expanded).exists();
                let missing = !exists && !has_unresolved_environment_reference(&expanded);
                out.push(BrokenRefObservation {
                    id: format!("shell:{base}:{verb}"),
                    kind: BrokenRefKind::ShellContextVerb,
                    source_location: format!(r"HKCU\{cmd_subkey}"),
                    raw_value: cmd,
                    target_path: expanded.clone(),
                    target_exists: exists,
                    volume: classify_volume_disposition(&expanded),
                });
                reporter.record(BrokenRefScanPhase::ShellVerbs, 1, missing)?;
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn collect_url_protocol_observations(
    out: &mut Vec<BrokenRefObservation>,
    reporter: &mut BrokenRefScanReporter<'_>,
) -> Result<(), PlatformError> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    // Custom URL protocol handlers (`HKCU\Software\Classes\<scheme>` with `URL Protocol` value)
    for scheme in enum_subkeys(HKEY_CURRENT_USER, r"Software\Classes", 512) {
        reporter.check_cancel()?;
        if scheme.starts_with('.') || scheme == "*" || scheme.eq_ignore_ascii_case("Directory") {
            continue;
        }
        let scheme_key = format!(r"Software\Classes\{scheme}");
        if read_reg_string(HKEY_CURRENT_USER, &scheme_key, "URL Protocol").is_none() {
            continue;
        }
        let cmd_key = format!(r"{scheme_key}\shell\open\command");
        if let Some(cmd) = read_reg_string(HKEY_CURRENT_USER, &cmd_key, "")
            && let Some(expanded) = extract_command_executable(&expand_env(&cmd))
        {
            let exists = Path::new(&expanded).exists();
            let missing = !exists && !has_unresolved_environment_reference(&expanded);
            out.push(BrokenRefObservation {
                id: format!("url:{scheme}"),
                kind: BrokenRefKind::UrlProtocolHandler,
                source_location: format!(r"HKCU\{cmd_key}"),
                raw_value: cmd,
                target_path: expanded.clone(),
                target_exists: exists,
                volume: classify_volume_disposition(&expanded),
            });
            reporter.record(BrokenRefScanPhase::UrlProtocols, 2, missing)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn collect_firewall_observations(
    out: &mut Vec<BrokenRefObservation>,
    reporter: &mut BrokenRefScanReporter<'_>,
) -> Result<(), PlatformError> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    let fw_key =
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
    for (name, val) in enum_string_values(HKEY_LOCAL_MACHINE, fw_key, 1024) {
        reporter.check_cancel()?;
        if let Some(app_path) = parse_firewall_rule_app_path(&val) {
            let expanded = expand_env(&app_path);
            let exists = Path::new(&expanded).exists();
            let missing = !exists && !has_unresolved_environment_reference(&expanded);
            out.push(BrokenRefObservation {
                id: format!("fw:{name}"),
                kind: BrokenRefKind::FirewallRule,
                source_location: format!(r"HKLM\{fw_key}\{name}"),
                raw_value: val,
                target_path: expanded.clone(),
                target_exists: exists,
                volume: classify_volume_disposition(&expanded),
            });
            reporter.record(BrokenRefScanPhase::FirewallRules, 3, missing)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn expand_env(input: &str) -> String {
    expand_environment_variables(input, |var| std::env::var(var).ok())
}

#[cfg(windows)]
fn read_reg_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW,
        RegOpenKeyExW,
    };
    use windows::core::PCWSTR;

    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = HKEY::default();
    // SAFETY: Opening a registry key read-only with a null-terminated subkey string.
    let open = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR::from_raw(sub_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut handle,
        )
    };
    if open.is_err() {
        return None;
    }

    let val_w: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_ptr = if value_name.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR::from_raw(val_w.as_ptr())
    };
    let mut size: u32 = 0;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    // SAFETY: Querying required byte length for a string registry value.
    let q1 = unsafe {
        RegGetValueW(
            handle,
            PCWSTR::null(),
            val_ptr,
            flags,
            None,
            None,
            Some(&mut size),
        )
    };
    let result = if q1.is_ok() && (2..=64 * 1024).contains(&size) {
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: Reading the string value into our allocated UTF-16 buffer.
        let q2 = unsafe {
            RegGetValueW(
                handle,
                PCWSTR::null(),
                val_ptr,
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if q2.is_ok() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        } else {
            None
        }
    } else if q1.is_ok() && size == 0 {
        Some(String::new())
    } else {
        None
    };

    // SAFETY: Closing the registry handle opened above.
    let _ = unsafe { RegCloseKey(handle) };
    result
}

#[cfg(windows)]
fn enum_subkeys(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    limit: usize,
) -> Vec<String> {
    use windows::Win32::System::Registry::{
        HKEY, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = HKEY::default();
    // SAFETY: Opening a registry key read-only to enumerate immediate subkeys.
    let open = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR::from_raw(sub_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut handle,
        )
    };
    if open.is_err() {
        return Vec::new();
    }

    let mut names = Vec::new();
    let mut buf = [0u16; 260];
    for idx in 0..limit {
        let mut len = buf.len() as u32;
        // SAFETY: Enumerating subkey `idx` into our stack UTF-16 buffer.
        let res = unsafe {
            RegEnumKeyExW(
                handle,
                idx as u32,
                Some(PWSTR::from_raw(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if res.is_err() {
            break;
        }
        names.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    // SAFETY: Closing the registry handle opened above.
    let _ = unsafe { RegCloseKey(handle) };
    names
}

#[cfg(windows)]
fn enum_string_values(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    limit: usize,
) -> Vec<(String, String)> {
    use windows::Win32::System::Registry::{
        HKEY, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = HKEY::default();
    // SAFETY: Opening a registry key read-only to enumerate string values.
    let open = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR::from_raw(sub_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut handle,
        )
    };
    if open.is_err() {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut name_buf = [0u16; 260];
    let mut data_buf = [0u8; 4096];
    for idx in 0..limit {
        let mut name_len = name_buf.len() as u32;
        let mut val_type = 0u32;
        let mut data_len = data_buf.len() as u32;
        // SAFETY: Enumerating registry value `idx` into stack buffers.
        let res = unsafe {
            RegEnumValueW(
                handle,
                idx as u32,
                Some(PWSTR::from_raw(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if res.is_err() {
            break;
        }
        if val_type != REG_SZ.0 && val_type != REG_EXPAND_SZ.0 {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let wide: Vec<u16> = data_buf[..data_len as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        let val = String::from_utf16_lossy(&wide[..end]);
        results.push((name, val));
    }
    // SAFETY: Closing the registry handle opened above.
    let _ = unsafe { RegCloseKey(handle) };
    results
}

/// Read the current user's `PATH` value (`HKCU\Environment\Path`) or the sandbox copy.
pub fn read_broken_user_path(sandbox_root: Option<&Path>) -> Result<Option<String>, PlatformError> {
    if let Some(sandbox) = sandbox_root {
        let file = sandbox.join("broken-refs").join("user-path.txt");
        return match fs::read_to_string(&file) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(PlatformError::Ipc {
                reason: "read sandbox user PATH",
            }),
        };
    }
    // Only reads HKCU\Environment\Path, never the machine PATH.
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::HKEY_CURRENT_USER;
        Ok(read_reg_string(HKEY_CURRENT_USER, "Environment", "Path"))
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

/// Write the current user's `PATH` value, or the sandbox copy.
pub fn write_broken_user_path(
    sandbox_root: Option<&Path>,
    value: &str,
) -> Result<(), PlatformError> {
    if let Some(sandbox) = sandbox_root {
        let dir = sandbox.join("broken-refs");
        fs::create_dir_all(&dir).map_err(|_| PlatformError::Ipc {
            reason: "create sandbox broken-refs",
        })?;
        return fs::write(dir.join("user-path.txt"), value).map_err(|_| PlatformError::Ipc {
            reason: "write sandbox user PATH",
        });
    }
    // Only modifies HKCU\Environment\Path, never the machine PATH.
    #[cfg(windows)]
    {
        write_hkcu_user_path(value)
    }
    #[cfg(not(windows))]
    {
        let _ = value;
        Err(PlatformError::Unsupported)
    }
}

/// Remove a user `PATH` entry after backup.
pub fn remove_broken_user_path_entry(dir: &str) -> Result<bool, PlatformError> {
    let sandbox = std::env::var_os("UNIS_SANDBOX_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    remove_broken_user_path_entry_in(sandbox.as_deref(), dir)
}

fn remove_broken_user_path_entry_in(
    sandbox_root: Option<&Path>,
    dir: &str,
) -> Result<bool, PlatformError> {
    let Some(current) = read_broken_user_path(sandbox_root)? else {
        return Ok(false);
    };
    let (updated, changed) = crate::remove_dir_from_path_value(&current, Path::new(dir));
    if !changed {
        return Ok(false);
    }
    write_broken_user_path(sandbox_root, &updated)?;
    Ok(true)
}

#[cfg(windows)]
fn write_hkcu_user_path(updated: &str) -> Result<(), PlatformError> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_EXPAND_SZ, RegCloseKey, RegOpenKeyExW,
        RegSetValueExW,
    };
    use windows::core::PCWSTR;

    let sub_w: Vec<u16> = "Environment"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut handle = HKEY::default();
    // SAFETY: Opening HKCU\Environment with KEY_SET_VALUE to update user PATH.
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR::from_raw(sub_w.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut handle,
        )
    };
    if open.is_err() {
        return Err(PlatformError::AccessDenied);
    }
    let val_w: Vec<u16> = "Path".encode_utf16().chain(std::iter::once(0)).collect();
    let data_w: Vec<u16> = updated.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes: &[u8] =
        // SAFETY: Viewing UTF-16 slice as raw bytes for RegSetValueExW.
        unsafe { std::slice::from_raw_parts(data_w.as_ptr().cast(), data_w.len() * 2) };
    // SAFETY: Writing REG_EXPAND_SZ value to HKCU\Environment\Path.
    let res = unsafe {
        RegSetValueExW(
            handle,
            PCWSTR::from_raw(val_w.as_ptr()),
            Some(0),
            REG_EXPAND_SZ,
            Some(bytes),
        )
    };
    // SAFETY: Closing the registry handle opened above.
    let _ = unsafe { RegCloseKey(handle) };
    if res.is_err() {
        Err(PlatformError::AccessDenied)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_paths_are_classified_as_removable_or_offline() {
        assert_eq!(
            classify_volume_disposition(r"\\fileserver\share\app.exe"),
            VolumeDisposition::RemovableOrOffline
        );
    }

    #[test]
    fn broken_ref_quarantine_backup_round_trips() {
        let temp = tempfile::tempdir().expect("tempdir");
        let item = BrokenRefCandidate {
            id: "path:0".to_string(),
            kind: BrokenRefKind::UserPathEntry,
            source_location: r"HKCU\Environment\Path".to_string(),
            raw_value: r"C:\Tools\Gone".to_string(),
            target_path: r"C:\Tools\Gone".to_string(),
            volume: VolumeDisposition::FixedLocal,
            actionable: true,
            note: "missing".to_string(),
        };
        let saved = save_broken_ref_backup(temp.path(), std::slice::from_ref(&item)).expect("save");
        let loaded = load_broken_ref_backup(temp.path(), &saved.backup_id).expect("load");
        assert_eq!(loaded.items, vec![item]);
    }

    #[test]
    fn sandbox_user_path_read_write_and_remove_round_trip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let sandbox = Some(temp.path());

        assert_eq!(read_broken_user_path(sandbox).expect("read"), None);
        write_broken_user_path(sandbox, r"C:\Tools\Gone;C:\Tools\Keep").expect("write");
        assert_eq!(
            read_broken_user_path(sandbox).expect("read").as_deref(),
            Some(r"C:\Tools\Gone;C:\Tools\Keep")
        );

        assert!(remove_broken_user_path_entry_in(sandbox, r"C:\Tools\Gone").expect("remove"));
        assert_eq!(
            read_broken_user_path(sandbox).expect("read").as_deref(),
            Some(r"C:\Tools\Keep")
        );
        assert!(!remove_broken_user_path_entry_in(sandbox, r"C:\Tools\Gone").expect("idempotent"));
    }

    #[test]
    fn trims_quotes_around_path_entries_before_checking_them() {
        assert_eq!(
            trim_path_entry(r#"  "C:\Tools\Contoso"  "#),
            r"C:\Tools\Contoso"
        );
        assert_eq!(trim_path_entry(r"%ContosoHome%\bin"), r"%ContosoHome%\bin");
        assert_eq!(
            trim_path_entry(r#""C:\Tools\Contoso"#),
            r#""C:\Tools\Contoso"#
        );
        assert_eq!(trim_path_entry(r#""""#), "");
    }

    #[derive(Default)]
    struct RecordingBrokenRefObserver {
        progress: Vec<BrokenRefScanProgress>,
        cancel: bool,
    }

    impl BrokenRefScanObserver for RecordingBrokenRefObserver {
        fn progress(&mut self, progress: BrokenRefScanProgress) {
            self.progress.push(progress);
        }

        fn should_cancel(&self) -> bool {
            self.cancel
        }
    }

    #[test]
    fn broken_ref_reporter_throttles_progress_and_honors_cancellation() {
        let mut observer = RecordingBrokenRefObserver::default();
        {
            let mut reporter = BrokenRefScanReporter::new(&mut observer, 5);
            reporter
                .enter(BrokenRefScanPhase::UserPath, 0)
                .expect("enter phase");
            for index in 0..20 {
                reporter
                    .record(BrokenRefScanPhase::UserPath, 0, index % 2 == 0)
                    .expect("record reference");
            }
            reporter.finish_phase(BrokenRefScanPhase::UserPath, 0);
        }
        let last = observer.progress.last().expect("progress");
        assert_eq!(last.phase, BrokenRefScanPhase::UserPath);
        assert_eq!(last.phase_count, 5);
        assert_eq!(last.entries_checked, 20);
        assert_eq!(last.candidates_found, 10);
        assert!(
            observer.progress.len() < 20,
            "progress reports are throttled"
        );

        let mut cancelled = RecordingBrokenRefObserver {
            cancel: true,
            ..Default::default()
        };
        let mut reporter = BrokenRefScanReporter::new(&mut cancelled, 4);
        assert!(matches!(
            reporter.enter(BrokenRefScanPhase::UserPath, 0),
            Err(PlatformError::ScanCancelled)
        ));
        assert!(cancelled.progress.is_empty());
    }
}
