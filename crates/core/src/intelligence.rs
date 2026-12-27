//! Zero-daemon re-appearance detection, install-cohort bundle hints, exclusions, custom rules,
//! and structured permission-denied recovery models.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    HistoryKind, InstalledApp, LeftoverCandidate, LeftoverExclusions, LeftoverTarget,
    OperationHistory, RemovalState, parse_install_date,
};

/// An application that was previously confirmed removed in local History but is installed again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReappearedApp {
    pub app_id: String,
    pub app_name: String,
    pub prior_uninstalled_at: u64,
    pub current_version: Option<String>,
    pub current_install_date: Option<String>,
}

/// Compare current installed apps against confirmed-removed local History entries in memory.
pub fn detect_reappeared_apps(
    apps: &[InstalledApp],
    history: &OperationHistory,
    dismissed_ids: &[String],
) -> Vec<ReappearedApp> {
    let dismissed: BTreeSet<String> = dismissed_ids
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    // Latest confirmed-removed timestamp per app_id and per normalized app_name.
    let mut removed_by_id: BTreeMap<String, u64> = BTreeMap::new();
    let mut removed_by_name: BTreeMap<String, u64> = BTreeMap::new();

    for entry in &history.entries {
        if let HistoryKind::Uninstall {
            app_id,
            app_name,
            receipt: Some(receipt),
            ..
        } = &entry.kind
            && receipt.verification.state == RemovalState::ConfirmedRemoved
        {
            let id_key = app_id.to_ascii_lowercase();
            removed_by_id
                .entry(id_key)
                .and_modify(|ts| *ts = (*ts).max(entry.timestamp))
                .or_insert(entry.timestamp);
            let name_key = app_name.trim().to_ascii_lowercase();
            if !name_key.is_empty() {
                removed_by_name
                    .entry(name_key)
                    .and_modify(|ts| *ts = (*ts).max(entry.timestamp))
                    .or_insert(entry.timestamp);
            }
        }
    }

    let mut reappeared = Vec::new();
    for app in apps {
        let id_key = app.id.to_ascii_lowercase();
        let name_key = app.name.trim().to_ascii_lowercase();
        if dismissed.contains(&id_key) || dismissed.contains(&name_key) {
            continue;
        }
        let prior = removed_by_id
            .get(&id_key)
            .copied()
            .or_else(|| removed_by_name.get(&name_key).copied());
        if let Some(prior_uninstalled_at) = prior {
            reappeared.push(ReappearedApp {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                prior_uninstalled_at,
                current_version: app.version.clone(),
                current_install_date: app.install_date.clone(),
            });
        }
    }
    reappeared
}

/// Shared clue linking apps installed together in an install cohort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CohortClue {
    SameDateAndPublisher,
    SameDateAndParentDirectory,
}

/// Read-only hint of companion apps likely installed alongside an anchor app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallCohortHint {
    pub anchor_app_id: String,
    pub related_app_ids: Vec<String>,
    pub clue: CohortClue,
}

/// Detect install cohorts for every app sharing install date (±1 day) and either publisher
/// or parent directory (excluding generic shared roots like `Program Files`).
pub fn detect_install_cohorts(apps: &[InstalledApp]) -> BTreeMap<String, InstallCohortHint> {
    let mut hints = BTreeMap::new();
    for (idx, anchor) in apps.iter().enumerate() {
        let Some(anchor_date) = anchor.install_date.as_deref().and_then(parse_install_date) else {
            continue;
        };
        let anchor_pub = anchor
            .publisher
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let anchor_parent = specific_parent_dir(anchor);

        let mut related = Vec::new();
        let mut clue = CohortClue::SameDateAndPublisher;

        for (other_idx, other) in apps.iter().enumerate() {
            if idx == other_idx || other.system_component || other.is_update {
                continue;
            }
            let Some(other_date) = other.install_date.as_deref().and_then(parse_install_date)
            else {
                continue;
            };
            if dates_within_one_day(anchor_date, other_date) {
                let same_pub = anchor_pub.is_some()
                    && other
                        .publisher
                        .as_deref()
                        .map(|p| p.trim().to_ascii_lowercase())
                        == anchor_pub;
                let same_parent =
                    anchor_parent.is_some() && specific_parent_dir(other) == anchor_parent;
                if same_parent {
                    clue = CohortClue::SameDateAndParentDirectory;
                    related.push(other.id.clone());
                } else if same_pub {
                    related.push(other.id.clone());
                }
            }
        }
        if !related.is_empty() {
            hints.insert(
                anchor.id.clone(),
                InstallCohortHint {
                    anchor_app_id: anchor.id.clone(),
                    related_app_ids: related,
                    clue,
                },
            );
        }
    }
    hints
}

fn dates_within_one_day(a: u32, b: u32) -> bool {
    a.abs_diff(b) <= 1
}

fn specific_parent_dir(app: &InstalledApp) -> Option<String> {
    let parent = app.install_location.as_deref()?.parent()?;
    let lower = parent
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    if lower.is_empty()
        || lower.ends_with(":\\program files")
        || lower.ends_with(":\\program files (x86)")
        || lower.ends_with(":\\programdata")
        || lower.ends_with("\\appdata\\local")
        || lower.ends_with("\\appdata\\roaming")
        || lower.len() <= 3
    {
        return None;
    }
    Some(lower)
}

/// Current schema version for user-editable custom leftover rules (`%APPDATA%\unis\rules.json`).
pub const CUSTOM_RULES_SCHEMA_VERSION: u32 = 1;

/// One user-defined rule extending or suppressing leftover candidates for matching apps.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomRule {
    pub id: String,
    /// Case-insensitive substring or exact app name pattern.
    pub app_pattern: String,
    pub extra_paths: Vec<String>,
    pub extra_registry_keys: Vec<String>,
    pub ignore_paths: Vec<String>,
}

/// Root JSON document stored in `%APPDATA%\unis\rules.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomRulesFile {
    pub schema_version: u32,
    pub rules: Vec<CustomRule>,
}

impl Default for CustomRulesFile {
    fn default() -> Self {
        Self {
            schema_version: CUSTOM_RULES_SCHEMA_VERSION,
            rules: Vec::new(),
        }
    }
}

/// Parse a user-editable custom rules JSON document.
pub fn parse_custom_rules_json(raw: &str) -> Result<CustomRulesFile, serde_json::Error> {
    serde_json::from_str(raw)
}

/// Filter leftover candidates by persisted user exclusions and custom rule ignore patterns.
pub fn filter_excluded_candidates(
    candidates: Vec<LeftoverCandidate>,
    exclusions: &LeftoverExclusions,
    custom_rules: Option<&CustomRulesFile>,
) -> Vec<LeftoverCandidate> {
    let excluded_paths: Vec<String> = exclusions
        .paths
        .iter()
        .chain(
            custom_rules
                .into_iter()
                .flat_map(|f| f.rules.iter().flat_map(|r| r.ignore_paths.iter())),
        )
        .map(|p| p.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let excluded_regs: Vec<String> = exclusions
        .registry_keys
        .iter()
        .map(|k| k.trim().trim_end_matches('\\').to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();

    candidates
        .into_iter()
        .filter(|candidate| match &candidate.target {
            LeftoverTarget::FileSystem(path) => {
                let norm = path
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/'])
                    .to_ascii_lowercase();
                !excluded_paths
                    .iter()
                    .any(|ex| norm == *ex || norm.starts_with(&format!("{ex}\\")))
            }
            LeftoverTarget::RegistryKey(key) | LeftoverTarget::RegistryValue { key, .. } => {
                let hive_prefix = match key.hive {
                    crate::RegistryHive::CurrentUser => "hkcu",
                    crate::RegistryHive::LocalMachine => "hklm",
                };
                let full = format!(
                    "{hive_prefix}\\{}",
                    key.path.trim_end_matches('\\').to_ascii_lowercase()
                );
                let rel = key.path.trim_end_matches('\\').to_ascii_lowercase();
                !excluded_regs.iter().any(|ex| {
                    full == *ex
                        || full.starts_with(&format!("{ex}\\"))
                        || rel == *ex
                        || rel.starts_with(&format!("{ex}\\"))
                })
            }
        })
        .collect()
}

/// Read-only Authenticode code-signing status of an executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthenticodeStatus {
    SignedValid,
    SignedUntrusted,
    Unsigned,
    #[default]
    Unknown,
}

/// Optional rich metadata loaded lazily for details, CLI info, and intelligence hints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppEnrichment {
    pub app_id: String,
    pub modify_path: Option<String>,
    pub url_info_about: Option<String>,
    pub help_link: Option<String>,
    pub no_modify: bool,
    pub no_remove: bool,
    pub signature_status: AuthenticodeStatus,
    pub silent_hint: Option<crate::SilentHint>,
    pub broken: Option<crate::BrokenEntryStatus>,
    pub footprint: Option<crate::DiskFootprintBreakdown>,
}

/// Structured evidence surfaced when an operation fails due to Windows access permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionDeniedRecovery {
    pub operation: String,
    pub target: Option<String>,
    pub win32_code: Option<u32>,
    pub can_retry_elevated: bool,
    pub recommend_windows_settings: bool,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{
        AppSource, InstallScope, LeftoverSource, OwnershipEvidence, RegistryHive, RegistryView,
        UninstallReceipt, UninstallVerification,
    };

    fn make_app(id: &str, name: &str, pub_name: &str, date: &str, loc: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: Some("1.0".to_string()),
            publisher: Some(pub_name.to_string()),
            install_location: Some(PathBuf::from(loc)),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: Some(date.to_string()),
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    #[test]
    fn detects_reappeared_apps_and_respects_dismissals() {
        let app = make_app(
            "contoso",
            "Contoso Editor",
            "Contoso",
            "20260401",
            r"C:\Program Files\Contoso",
        );
        let mut history = OperationHistory::default();
        history.push(
            1_700_000_000,
            HistoryKind::Uninstall {
                app_id: "contoso".to_string(),
                app_name: "Contoso Editor".to_string(),
                receipt: Some(UninstallReceipt {
                    app_id: "contoso".to_string(),
                    app_name: "Contoso Editor".to_string(),
                    install_location: Some(r"C:\Program Files\Contoso".to_string()),
                    outcome: crate::ExitOutcome::Success,
                    exit_code: Some(0),
                    elevated: false,
                    process_left_running: false,
                    verification: UninstallVerification {
                        state: RemovalState::ConfirmedRemoved,
                        registration_present: Some(false),
                        installation_present: Some(false),
                    },
                    cleanup: crate::CleanupReceipt::default(),
                    irreversible_changes: Vec::new(),
                }),
                error: None,
                rechecked_at: None,
            },
        );
        let found = detect_reappeared_apps(std::slice::from_ref(&app), &history, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].prior_uninstalled_at, 1_700_000_000);

        let dismissed = detect_reappeared_apps(&[app], &history, &["contoso".to_string()]);
        assert!(dismissed.is_empty());
    }

    #[test]
    fn detects_install_cohort_companions_by_date_and_publisher_or_parent() {
        let a = make_app(
            "a",
            "Contoso Studio",
            "Contoso",
            "20260410",
            r"C:\Program Files\ContosoSuite\Studio",
        );
        let b = make_app(
            "b",
            "Contoso Updater",
            "Contoso",
            "20260410",
            r"C:\Program Files\ContosoSuite\Updater",
        );
        let c = make_app(
            "c",
            "Fabrikam Note",
            "Fabrikam",
            "20250101",
            r"C:\Program Files\Fabrikam",
        );
        let hints = detect_install_cohorts(&[a, b, c]);
        let studio = hints.get("a").expect("cohort hint for Studio");
        assert_eq!(studio.related_app_ids, vec!["b"]);
        assert_eq!(studio.clue, CohortClue::SameDateAndParentDirectory);
        assert!(!hints.contains_key("c"));
    }

    #[test]
    fn filters_excluded_paths_and_registry_keys_case_insensitively() {
        let candidates = vec![
            LeftoverCandidate {
                target: LeftoverTarget::FileSystem(PathBuf::from(
                    r"C:\Users\Contoso\AppData\Roaming\KeepMe\cfg.ini",
                )),
                source: LeftoverSource::ApplicationData,
                ownership: OwnershipEvidence::NameMatch,
                path_facts: None,
            },
            LeftoverCandidate {
                target: LeftoverTarget::RegistryKey(crate::RegistryKeyRef::new(
                    RegistryHive::CurrentUser,
                    RegistryView::Registry64,
                    r"Software\KeepReg\Sub",
                )),
                source: LeftoverSource::SoftwareRegistryKey,
                ownership: OwnershipEvidence::NameMatch,
                path_facts: None,
            },
            LeftoverCandidate {
                target: LeftoverTarget::FileSystem(PathBuf::from(
                    r"C:\Users\Contoso\AppData\Local\DropMe",
                )),
                source: LeftoverSource::ApplicationData,
                ownership: OwnershipEvidence::NameMatch,
                path_facts: None,
            },
        ];
        let exclusions = LeftoverExclusions {
            paths: vec![r"c:\users\contoso\appdata\roaming\keepme".to_string()],
            registry_keys: vec![r"hkcu\software\keepreg".to_string()],
            app_ids: Vec::new(),
        };
        let remaining = filter_excluded_candidates(candidates, &exclusions, None);
        assert_eq!(remaining.len(), 1);
    }
}
