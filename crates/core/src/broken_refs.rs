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
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let path = rest[..end].trim();
        return (!path.is_empty()).then(|| path.to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".com", ".bat", ".cmd", ".msc"] {
        if let Some(pos) = lower.find(ext) {
            let end = pos + ext.len();
            let candidate = trimmed[..end].trim();
            if !candidate.is_empty() {
                return Some(candidate.to_string());
            }
        }
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| s.contains('\\') || s.contains(':'))
        .map(ToString::to_string)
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
