//! Broken-reference cleanup (404 sweeper): dead `PATH` entries, Shell context-menu verbs,
//! custom URL protocol handlers, and Windows Firewall rules whose target no longer exists.
//!
//! Restricts actionable dead-reference reporting to **fixed local volumes**, explicitly
//! flagging missing targets on offline/removable/network volumes to prevent false positives.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{SystemLocations, is_hard_forbidden_path};

/// Source category of a discovered broken reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrokenRefKind {
    UserPathEntry,
    ShellContextVerb,
    UrlProtocolHandler,
    FirewallRule,
}

/// Disposition of the drive/volume hosting the referenced path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VolumeDisposition {
    /// Fixed local volume (`DRIVE_FIXED`): missing target is a true dead reference.
    FixedLocal,
    /// Removable, network, UNC, or offline drive: never marked actionable to avoid false positives.
    RemovableOrOffline,
}

/// Raw reference observation gathered read-only by `unis-platform`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenRefObservation {
    pub id: String,
    pub kind: BrokenRefKind,
    /// Human-readable location (e.g. `HKCU\Environment\Path`, `HKCU\Software\Classes\...`).
    pub source_location: String,
    /// Raw value stored in the registry/environment so quarantine backups can restore it cleanly.
    pub raw_value: String,
    /// Extracted target file or folder path whose existence was checked.
    pub target_path: String,
    pub target_exists: bool,
    pub volume: VolumeDisposition,
}

/// Evaluated broken-reference candidate ready for user review or backup-first cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenRefCandidate {
    pub id: String,
    pub kind: BrokenRefKind,
    pub source_location: String,
    pub raw_value: String,
    pub target_path: String,
    pub volume: VolumeDisposition,
    /// Actionable only when on a fixed local volume and not a hard-protected OS path.
    pub actionable: bool,
    pub note: String,
}

/// Summary report returned by the 404 broken-reference sweeper.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrokenRefSweepReport {
    pub scanned_count: usize,
    pub broken: Vec<BrokenRefCandidate>,
    pub skipped_offline_or_removable: Vec<BrokenRefCandidate>,
}

/// Quarantine snapshot allowing clean restoration of swept references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenRefBackupSnapshot {
    pub schema_version: u32,
    pub backup_id: String,
    pub created_at: u64,
    pub items: Vec<BrokenRefCandidate>,
}

/// Result of removing selected broken references after optional quarantine backup.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrokenRefCleanupOutcome {
    pub removed: usize,
    pub skipped: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
}

/// Extract the leading executable path from a Windows Shell/URL command string
/// (handles quoted paths, unquoted `.exe` paths, and ignores `%1` / flags).
pub fn extract_command_executable(command: &str) -> Option<String> {
    let mut current = command.trim();
    for _ in 0..4 {
        let Some(inner) = cmd_inner_command(current) else {
            return extract_leaf_executable(current);
        };
        let inner = inner.trim();
        current = if inner.starts_with("\"\"") && inner.ends_with('"') && inner.len() >= 2 {
            &inner[1..inner.len() - 1]
        } else {
            inner
        };
    }
    extract_leaf_executable(current)
}

fn extract_leaf_executable(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let path = rest[..end].trim();
        return (!path.is_empty()).then(|| path.to_string());
    }
    let mut quoted = trimmed;
    while let Some(start) = quoted.find('"') {
        let after = &quoted[start + 1..];
        let Some(end) = after.find('"') else {
            break;
        };
        let inner = after[..end].trim();
        if inner.contains(['\\', ':', '/'])
            && let Some(path) = extract_leaf_executable(inner)
        {
            return Some(path);
        }
        quoted = &after[end + 1..];
    }
    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".com", ".bat", ".cmd", ".msc"] {
        let mut search_from = 0;
        while let Some(relative) = lower[search_from..].find(ext) {
            let end = search_from + relative + ext.len();
            let boundary_ok = trimmed[end..]
                .chars()
                .next()
                .is_none_or(|ch| ch.is_whitespace() || matches!(ch, '"' | ','));
            if boundary_ok {
                let candidate = trimmed[..end].trim();
                let candidate = drive_path_suffix(candidate).unwrap_or(candidate);
                if !candidate.is_empty() && candidate.contains(['\\', ':', '/']) {
                    return Some(candidate.to_string());
                }
            }
            search_from = end;
        }
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| s.contains('\\') || s.contains(':'))
        .map(ToString::to_string)
}

fn drive_path_suffix(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    for index in 0..bytes.len().saturating_sub(2) {
        if bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && matches!(bytes[index + 2], b'\\' | b'/')
            && (index == 0 || bytes[index - 1].is_ascii_whitespace())
        {
            return Some(&value[index..]);
        }
    }
    None
}

fn cmd_inner_command(command: &str) -> Option<&str> {
    let (first, rest) = split_first_token(command)?;
    let executable = first.trim_matches('"');
    let lower = executable.to_ascii_lowercase();
    let is_cmd = lower == "cmd"
        || lower == "cmd.exe"
        || lower.ends_with("\\cmd.exe")
        || lower.ends_with("/cmd.exe");
    if !is_cmd {
        return None;
    }
    let mut rest = rest.trim_start();
    loop {
        let (token, after) = split_first_token(rest)?;
        if token.eq_ignore_ascii_case("/c") {
            let inner = after.trim_start();
            return (!inner.is_empty()).then_some(inner);
        }
        if !token.starts_with('/') {
            return None;
        }
        rest = after.trim_start();
    }
}

fn split_first_token(value: &str) -> Option<(&str, &str)> {
    let value = value.trim_start();
    if value.is_empty() {
        return None;
    }
    if let Some(rest) = value.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((&value[..end + 2], &rest[end + 1..]));
    }
    let end = value.find(char::is_whitespace).unwrap_or(value.len());
    Some((&value[..end], &value[end..]))
}

/// Extract the `App=<path>` field from a Windows Firewall rule registry value (`v2.31|Action=Allow|...|App=C:\...|`).
pub fn parse_firewall_rule_app_path(rule_value: &str) -> Option<String> {
    for segment in rule_value.split('|') {
        if let Some(app) = segment.strip_prefix("App=") {
            let trimmed = app.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("System") {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Evaluate raw reference observations into actionable fixed-volume dead references vs
/// skipped offline/removable-drive notices.
pub fn evaluate_broken_ref_candidates(
    observations: &[BrokenRefObservation],
    skip_offline_drives: bool,
) -> BrokenRefSweepReport {
    let mut report = BrokenRefSweepReport {
        scanned_count: observations.len(),
        broken: Vec::new(),
        skipped_offline_or_removable: Vec::new(),
    };

    for obs in observations {
        if obs.target_exists || obs.target_path.trim().is_empty() {
            continue;
        }
        if has_unresolved_environment_reference(&obs.target_path) {
            continue;
        }
        let locations = SystemLocations {
            windows_dir: Some(PathBuf::from(r"C:\Windows")),
            program_files: Some(PathBuf::from(r"C:\Program Files")),
            program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
            ..SystemLocations::default()
        };
        if is_hard_forbidden_path(Path::new(&obs.target_path), &locations) {
            continue;
        }
        match obs.volume {
            VolumeDisposition::FixedLocal => {
                report.broken.push(BrokenRefCandidate {
                    id: obs.id.clone(),
                    kind: obs.kind,
                    source_location: obs.source_location.clone(),
                    raw_value: obs.raw_value.clone(),
                    target_path: obs.target_path.clone(),
                    volume: obs.volume,
                    actionable: true,
                    note: "Target no longer exists on a fixed local drive.".to_string(),
                });
            }
            VolumeDisposition::RemovableOrOffline => {
                let candidate = BrokenRefCandidate {
                    id: obs.id.clone(),
                    kind: obs.kind,
                    source_location: obs.source_location.clone(),
                    raw_value: obs.raw_value.clone(),
                    target_path: obs.target_path.clone(),
                    volume: obs.volume,
                    actionable: false,
                    note: "Target resides on a removable, network, or offline volume; skipped to prevent false positives.".to_string(),
                };
                if skip_offline_drives {
                    report.skipped_offline_or_removable.push(candidate);
                } else {
                    report.broken.push(candidate);
                }
            }
        }
    }

    report
}

/// Whether `value` still contains a `%NAME%` placeholder that was not expanded.
///
/// The environment variable may be defined only in another logon session, so a
/// sweep must skip the entry rather than report a missing target.
pub fn has_unresolved_environment_reference(value: &str) -> bool {
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            return false;
        };
        if end > 0 {
            return true;
        }
        rest = &after[end + 1..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_command_and_firewall_executables() {
        assert_eq!(
            extract_command_executable(r#""C:\Program Files\Contoso\app.exe" "%1""#).as_deref(),
            Some(r"C:\Program Files\Contoso\app.exe")
        );
        assert_eq!(
            extract_command_executable(r"C:\Tools\Contoso Tool\run.exe /open %1").as_deref(),
            Some(r"C:\Tools\Contoso Tool\run.exe")
        );
        assert_eq!(
            extract_command_executable(r#"cmd.exe /c "C:\Program Files\Contoso\app.exe" "%1""#)
                .as_deref(),
            Some(r"C:\Program Files\Contoso\app.exe")
        );
        assert_eq!(
            extract_command_executable(
                r#"C:\Windows\System32\cmd.exe /d /s /c ""C:\Tools\Contoso Tool\run.exe" --open""#
            )
            .as_deref(),
            Some(r"C:\Tools\Contoso Tool\run.exe")
        );
        assert_eq!(
            extract_command_executable(r"C:\Tools\my.exe.tools\run.exe --flag").as_deref(),
            Some(r"C:\Tools\my.exe.tools\run.exe")
        );
        assert_eq!(
            extract_command_executable(r#"start "" "C:\Tools\Contoso\gone.exe" "%1""#).as_deref(),
            Some(r"C:\Tools\Contoso\gone.exe")
        );
        assert_eq!(
            extract_command_executable(r"start C:\Tools\Contoso\gone.exe --open").as_deref(),
            Some(r"C:\Tools\Contoso\gone.exe")
        );
        assert_eq!(
            parse_firewall_rule_app_path(
                r"v2.31|Action=Allow|Active=TRUE|Dir=In|App=C:\Games\Contoso\game.exe|Name=Contoso|"
            )
            .as_deref(),
            Some(r"C:\Games\Contoso\game.exe")
        );
        assert_eq!(
            parse_firewall_rule_app_path("v2.31|Action=Allow|App=System|Name=Kernel|"),
            None
        );
    }

    #[test]
    fn evaluates_fixed_volume_dead_refs_and_flags_removable_drives_safely() {
        let obs = vec![
            BrokenRefObservation {
                id: "path:1".to_string(),
                kind: BrokenRefKind::UserPathEntry,
                source_location: r"HKCU\Environment\Path".to_string(),
                raw_value: r"C:\Tools\MissingContoso".to_string(),
                target_path: r"C:\Tools\MissingContoso".to_string(),
                target_exists: false,
                volume: VolumeDisposition::FixedLocal,
            },
            BrokenRefObservation {
                id: "path:usb".to_string(),
                kind: BrokenRefKind::UserPathEntry,
                source_location: r"HKCU\Environment\Path".to_string(),
                raw_value: r"E:\PortableUsb\Tools".to_string(),
                target_path: r"E:\PortableUsb\Tools".to_string(),
                target_exists: false,
                volume: VolumeDisposition::RemovableOrOffline,
            },
            BrokenRefObservation {
                id: "path:ok".to_string(),
                kind: BrokenRefKind::UserPathEntry,
                source_location: r"HKCU\Environment\Path".to_string(),
                raw_value: r"C:\Tools\Present".to_string(),
                target_path: r"C:\Tools\Present".to_string(),
                target_exists: true,
                volume: VolumeDisposition::FixedLocal,
            },
        ];

        let report = evaluate_broken_ref_candidates(&obs, true);
        assert_eq!(report.scanned_count, 3);
        assert_eq!(report.broken.len(), 1);
        assert!(report.broken[0].actionable);
        assert_eq!(report.skipped_offline_or_removable.len(), 1);
        assert!(!report.skipped_offline_or_removable[0].actionable);
    }

    #[test]
    fn skips_unresolved_environment_references_instead_of_reporting_them_broken() {
        let unresolved = BrokenRefObservation {
            id: "path:env".to_string(),
            kind: BrokenRefKind::UserPathEntry,
            source_location: r"HKCU\Environment\Path".to_string(),
            raw_value: r"%ContosoHome%\bin".to_string(),
            target_path: r"%ContosoHome%\bin".to_string(),
            target_exists: false,
            volume: VolumeDisposition::FixedLocal,
        };
        let report = evaluate_broken_ref_candidates(&[unresolved], true);
        assert!(report.broken.is_empty());
        assert!(report.skipped_offline_or_removable.is_empty());

        assert!(has_unresolved_environment_reference(r"%ContosoHome%\bin"));
        assert!(has_unresolved_environment_reference(
            r"%ProgramFiles(x86)%\Contoso"
        ));
        assert!(!has_unresolved_environment_reference(r"C:\Tools\Contoso"));
        assert!(!has_unresolved_environment_reference(
            r"C:\100% Complete\bin"
        ));
        assert!(!has_unresolved_environment_reference(""));
    }
}
