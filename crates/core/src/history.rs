//! Local operation timeline and the recovery facts kept for each outcome.
//!
//! The timeline is a bounded, newest-first list stored as JSON. It only keeps
//! what is needed to explain an outcome and to offer recovery: app identity,
//! verification state, quarantine identifiers, and counts.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{InstalledApp, RemovalState, UninstallReceipt, UninstallVerification};

/// Version written to the history file.
pub const HISTORY_VERSION: u32 = 1;
/// Oldest entries are dropped once the timeline reaches this length.
pub const MAX_HISTORY_ENTRIES: usize = 200;
/// Most recent successful uninstall names offered as extra global-scan hints.
pub const MAX_UNINSTALL_NAME_HINTS: usize = 16;

/// Persisted timeline of uninstall, cleanup, and restore outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationHistory {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<HistoryEntry>,
}

fn default_version() -> u32 {
    HISTORY_VERSION
}

impl Default for OperationHistory {
    fn default() -> Self {
        Self {
            version: HISTORY_VERSION,
            entries: Vec::new(),
        }
    }
}

/// One outcome in the local timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Seconds since the Unix epoch, used for ordering and display.
    pub timestamp: u64,
    #[serde(flatten)]
    pub kind: HistoryKind,
}

/// What happened, with just enough detail to review and recover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryKind {
    Uninstall {
        app_id: String,
        app_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<UninstallReceipt>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rechecked_at: Option<u64>,
    },
    Cleanup {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        backup_id: Option<String>,
        quarantined_targets: usize,
        permanently_deleted_targets: usize,
        skipped_targets: usize,
        #[serde(default)]
        cancelled: bool,
        #[serde(default)]
        rolled_back: bool,
    },
    Restore {
        backup_id: String,
        restored_targets: usize,
        overwritten_targets: usize,
        /// True when only some of the backup's targets were restored.
        #[serde(default)]
        selected: bool,
    },
}

/// An uninstall that is still waiting for its reboot check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRecheck {
    pub entry_id: String,
    pub app_id: String,
    pub install_location: Option<String>,
}

impl OperationHistory {
    /// Sort newest first and drop entries beyond the retention limit.
    pub fn normalized(mut self) -> Self {
        self.version = HISTORY_VERSION;
        self.entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));
        self.entries.truncate(MAX_HISTORY_ENTRIES);
        self
    }

    /// Record a new outcome as the newest entry and return its identifier.
    pub fn push(&mut self, timestamp: u64, kind: HistoryKind) -> String {
        let mut suffix = 0_u32;
        let id = loop {
            let candidate = if suffix == 0 {
                timestamp.to_string()
            } else {
                format!("{timestamp}-{suffix}")
            };
            if !self.entries.iter().any(|entry| entry.id == candidate) {
                break candidate;
            }
            suffix = suffix.saturating_add(1);
        };
        self.entries.insert(
            0,
            HistoryEntry {
                id: id.clone(),
                timestamp,
                kind,
            },
        );
        self.entries.truncate(MAX_HISTORY_ENTRIES);
        id
    }

    pub fn entry(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Names of recently uninstalled applications, newest first.
    ///
    /// A global leftover scan uses these as additional name-match hints so
    /// shortcuts, registry keys, and scheduled tasks that no longer share a
    /// folder name with a discovered directory are still searched. Failed
    /// uninstall attempts are skipped because the app is usually still
    /// installed and would only add noise.
    pub fn uninstalled_app_name_hints(&self) -> Vec<String> {
        let mut entries: Vec<&HistoryEntry> = self.entries.iter().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));
        let mut seen = BTreeSet::new();
        let mut names = Vec::new();
        for entry in entries {
            let HistoryKind::Uninstall {
                app_name,
                receipt: Some(receipt),
                error: None,
                ..
            } = &entry.kind
            else {
                continue;
            };
            if !matches!(
                receipt.outcome,
                crate::ExitOutcome::Success | crate::ExitOutcome::SuccessRebootRequired
            ) {
                continue;
            }
            let name = app_name.trim();
            if name.chars().count() < 3 {
                continue;
            }
            if seen.insert(name.to_lowercase()) {
                names.push(name.to_string());
                if names.len() >= MAX_UNINSTALL_NAME_HINTS {
                    break;
                }
            }
        }
        names
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    pub fn has_reboot_pending(&self) -> bool {
        !self.pending_rechecks().is_empty()
    }

    /// Uninstalls whose removal was still waiting for a restart.
    pub fn pending_rechecks(&self) -> Vec<PendingRecheck> {
        self.entries
            .iter()
            .filter_map(|entry| match &entry.kind {
                HistoryKind::Uninstall {
                    app_id,
                    receipt: Some(receipt),
                    rechecked_at: None,
                    ..
                } if receipt.verification.state == RemovalState::RebootPending => {
                    Some(PendingRecheck {
                        entry_id: entry.id.clone(),
                        app_id: app_id.clone(),
                        install_location: receipt.install_location.clone(),
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// Apply a fresh observation to a reboot-pending uninstall.
    ///
    /// Returns `false` when the entry is missing, is not a reboot-pending
    /// uninstall, or was already rechecked.
    pub fn apply_recheck(
        &mut self,
        entry_id: &str,
        now: u64,
        remaining: Option<&[InstalledApp]>,
        installation_present: Option<bool>,
    ) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == entry_id) else {
            return false;
        };
        let HistoryKind::Uninstall {
            app_id,
            receipt: Some(receipt),
            rechecked_at,
            ..
        } = &mut entry.kind
        else {
            return false;
        };
        if receipt.verification.state != RemovalState::RebootPending {
            return false;
        }
        let verification = UninstallVerification::recheck(
            app_id,
            receipt.install_location.is_some(),
            remaining,
            installation_present,
        );
        if verification.state == RemovalState::RebootPending {
            return false;
        }
        receipt.verification = verification;
        *rechecked_at = Some(now);
        true
    }
}

impl HistoryEntry {
    /// True when this entry describes a cleanup whose quarantine still exists
    /// and can be offered for recovery.
    pub fn restorable_backup(&self) -> Option<&str> {
        match &self.kind {
            HistoryKind::Cleanup {
                backup_id: Some(backup_id),
                quarantined_targets,
                ..
            } if *quarantined_targets > 0 => Some(backup_id),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AppSource, ExitOutcome, InstallScope, RegistryHive, RegistryView, UninstallMode,
        UninstallResult,
    };

    fn uninstall_kind_for(app_name: &str, outcome: ExitOutcome) -> HistoryKind {
        let app = InstalledApp {
            id: format!("registry:hkcu:64:{app_name}"),
            name: app_name.to_string(),
            version: None,
            publisher: None,
            install_location: Some(r"C:\Program Files\Contoso".into()),
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        };
        let result = UninstallResult {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            mode: UninstallMode::Silent,
            outcome,
            exit_code: Some(0),
            elevated: false,
            process_left_running: false,
        };
        let receipt = UninstallReceipt::after_vendor(&app, &result, Some(&[]), Some(false));
        HistoryKind::Uninstall {
            app_id: app.id,
            app_name: app.name,
            receipt: Some(receipt),
            error: None,
            rechecked_at: None,
        }
    }

    fn uninstall_kind(outcome: ExitOutcome) -> HistoryKind {
        uninstall_kind_for("Contoso Editor", outcome)
    }

    #[test]
    fn keeps_newest_first_and_assigns_unique_ids() {
        let mut history = OperationHistory::default();
        let first = history.push(
            1_700_000_000,
            HistoryKind::Restore {
                backup_id: "1700000000-contoso".to_string(),
                restored_targets: 2,
                overwritten_targets: 0,
                selected: false,
            },
        );
        let second = history.push(
            1_700_000_000,
            HistoryKind::Restore {
                backup_id: "1700000000-contoso".to_string(),
                restored_targets: 1,
                overwritten_targets: 1,
                selected: true,
            },
        );
        assert_eq!(first, "1700000000");
        assert_eq!(second, "1700000000-1");
        assert_eq!(history.entries[0].id, "1700000000-1");

        let newer = history.push(
            1_700_000_100,
            HistoryKind::Cleanup {
                app_name: Some("Contoso Editor".to_string()),
                backup_id: Some("1700000100-contoso".to_string()),
                quarantined_targets: 3,
                permanently_deleted_targets: 0,
                skipped_targets: 1,
                cancelled: false,
                rolled_back: false,
            },
        );
        assert_eq!(history.entries[0].id, newer);
        assert_eq!(
            history.entries[0].restorable_backup(),
            Some("1700000100-contoso")
        );
        assert!(history.entries[1].restorable_backup().is_none());
    }

    #[test]
    fn bounds_the_timeline_and_normalizes_order() {
        let mut history = OperationHistory::default();
        for index in 0..(MAX_HISTORY_ENTRIES + 5) {
            history.push(
                1_000 + index as u64,
                HistoryKind::Restore {
                    backup_id: "backup".to_string(),
                    restored_targets: 1,
                    overwritten_targets: 0,
                    selected: false,
                },
            );
        }
        assert_eq!(history.entries.len(), MAX_HISTORY_ENTRIES);
        assert!(history.entries[0].timestamp > history.entries[1].timestamp);

        let mut unsorted = history.clone();
        unsorted.entries.reverse();
        let normalized = unsorted.normalized();
        assert_eq!(
            normalized.entries[0].timestamp,
            history.entries[0].timestamp
        );
    }

    #[test]
    fn rechecks_only_reboot_pending_uninstalls() {
        let mut history = OperationHistory::default();
        let id = history.push(
            1_700_000_000,
            uninstall_kind(ExitOutcome::SuccessRebootRequired),
        );
        assert!(history.has_reboot_pending());
        let pending = history.pending_rechecks();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].entry_id, id);
        assert_eq!(
            pending[0].install_location.as_deref(),
            Some(r"C:\Program Files\Contoso")
        );

        assert!(history.apply_recheck(&id, 1_700_000_100, Some(&[]), Some(false)));
        assert!(!history.has_reboot_pending());
        let HistoryKind::Uninstall {
            receipt: Some(receipt),
            rechecked_at,
            ..
        } = &history.entries[0].kind
        else {
            panic!("expected an uninstall entry");
        };
        assert_eq!(receipt.verification.state, RemovalState::ConfirmedRemoved);
        assert_eq!(*rechecked_at, Some(1_700_000_100));

        // A second recheck has nothing left to update.
        assert!(!history.apply_recheck(&id, 1_700_000_200, Some(&[]), Some(false)));

        let other = history.push(1_700_000_300, uninstall_kind(ExitOutcome::Success));
        assert!(!history.apply_recheck(&other, 1_700_000_400, Some(&[]), Some(false)));
    }

    #[test]
    fn timeline_round_trips_through_json() {
        let mut history = OperationHistory::default();
        history.push(
            1_700_000_000,
            uninstall_kind(ExitOutcome::SuccessRebootRequired),
        );
        history.push(
            1_700_000_100,
            HistoryKind::Cleanup {
                app_name: None,
                backup_id: None,
                quarantined_targets: 0,
                permanently_deleted_targets: 2,
                skipped_targets: 1,
                cancelled: false,
                rolled_back: false,
            },
        );
        let json = serde_json::to_string(&history).expect("serialize");
        let parsed: OperationHistory = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed.normalized(), history);
    }

    #[test]
    fn uninstalled_name_hints_use_successful_recent_names_case_insensitively() {
        let mut history = OperationHistory::default();
        history.push(
            1_700_000_100,
            uninstall_kind_for("Failed App", ExitOutcome::Failed),
        );
        history.push(
            1_700_000_200,
            uninstall_kind_for("ab", ExitOutcome::Success),
        );
        history.push(
            1_700_000_300,
            uninstall_kind_for("Contoso Editor", ExitOutcome::Success),
        );
        history.push(
            1_700_000_400,
            uninstall_kind_for("contoso editor", ExitOutcome::Success),
        );
        history.push(
            1_700_000_500,
            HistoryKind::Cleanup {
                app_name: Some("Fabrikam Viewer".to_string()),
                backup_id: None,
                quarantined_targets: 0,
                permanently_deleted_targets: 1,
                skipped_targets: 0,
                cancelled: false,
                rolled_back: false,
            },
        );
        history.push(
            1_700_000_600,
            uninstall_kind_for("Fabrikam Viewer", ExitOutcome::SuccessRebootRequired),
        );
        history.push(
            1_700_000_700,
            uninstall_kind_for("Cancelled App", ExitOutcome::UserCancelled),
        );

        assert_eq!(
            history.uninstalled_app_name_hints(),
            vec!["Fabrikam Viewer".to_string(), "contoso editor".to_string()]
        );
    }

    #[test]
    fn uninstalled_name_hints_are_capped_to_the_newest_entries() {
        let mut history = OperationHistory::default();
        for index in 0..(MAX_UNINSTALL_NAME_HINTS + 5) {
            history.push(
                1_700_000_000 + index as u64,
                uninstall_kind_for(&format!("Contoso App {index}"), ExitOutcome::Success),
            );
        }
        let hints = history.uninstalled_app_name_hints();
        assert_eq!(hints.len(), MAX_UNINSTALL_NAME_HINTS);
        let newest = format!("Contoso App {}", MAX_UNINSTALL_NAME_HINTS + 4);
        assert_eq!(hints.first().map(String::as_str), Some(newest.as_str()));
    }
}
