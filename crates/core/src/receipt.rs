//! Post-uninstall verification and the receipts kept for each operation.

use serde::{Deserialize, Serialize};

use crate::{ExitOutcome, InstalledApp, UninstallResult};

/// What unis could confirm after the vendor uninstaller exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalState {
    ConfirmedRemoved,
    RebootPending,
    StillPresent,
    Unknown,
}

/// Independently observed registration and installation state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallVerification {
    pub state: RemovalState,
    /// `None` means the installed-app inventory could not be read.
    pub registration_present: Option<bool>,
    /// `None` means the app had no install location or the path could not be checked.
    pub installation_present: Option<bool>,
}

impl UninstallVerification {
    pub fn observe(
        app: &InstalledApp,
        outcome: ExitOutcome,
        remaining: Option<&[InstalledApp]>,
        installation_present: Option<bool>,
    ) -> Self {
        let registration_present = registration_present(&app.id, remaining);
        let state = if outcome == ExitOutcome::SuccessRebootRequired {
            RemovalState::RebootPending
        } else if outcome == ExitOutcome::Success {
            success_state(
                registration_present,
                installation_present,
                app.install_location.is_some(),
            )
        } else if registration_present == Some(true) || installation_present == Some(true) {
            RemovalState::StillPresent
        } else {
            RemovalState::Unknown
        };
        Self {
            state,
            registration_present,
            installation_present,
        }
    }

    /// Re-observe a removal that was waiting for a reboot to finish.
    ///
    /// The outcome is no longer a vendor uninstaller exit, so only the
    /// registration and installation state decide the result.
    pub fn recheck(
        app_id: &str,
        has_install_location: bool,
        remaining: Option<&[InstalledApp]>,
        installation_present: Option<bool>,
    ) -> Self {
        let registration_present = registration_present(app_id, remaining);
        let state = success_state(
            registration_present,
            installation_present,
            has_install_location,
        );
        Self {
            state,
            registration_present,
            installation_present,
        }
    }
}

fn registration_present(app_id: &str, remaining: Option<&[InstalledApp]>) -> Option<bool> {
    remaining.map(|apps| {
        apps.iter()
            .any(|candidate| candidate.id.eq_ignore_ascii_case(app_id))
    })
}

fn success_state(
    registration_present: Option<bool>,
    installation_present: Option<bool>,
    has_install_location: bool,
) -> RemovalState {
    match (registration_present, installation_present) {
        (Some(false), Some(false)) => RemovalState::ConfirmedRemoved,
        (Some(false), None) if !has_install_location => RemovalState::ConfirmedRemoved,
        (Some(true), _) | (_, Some(true)) => RemovalState::StillPresent,
        _ => RemovalState::Unknown,
    }
}

/// Optional locked-file / reboot-delete recovery records attached to a cleanup receipt.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CleanupRecoveryReceipt {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reboot_delete_scheduled_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminated_processes: Vec<String>,
}

/// Quarantine and permanent-deletion facts accumulated after the uninstaller exited.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CleanupReceipt {
    pub quarantined_targets: usize,
    pub backup_id: Option<String>,
    pub permanent_deleted_targets: usize,
    pub skipped_targets: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Box<CleanupRecoveryReceipt>>,
}

/// A change that unis reports but cannot roll back from this receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IrreversibleChange {
    VendorUninstaller,
    PermanentCleanup { targets: usize },
}

/// The complete outcome of one guided uninstall operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallReceipt {
    pub app_id: String,
    pub app_name: String,
    /// Registered install location checked during verification, kept so a
    /// reboot-pending receipt can be rechecked in a later session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_location: Option<String>,
    pub outcome: ExitOutcome,
    pub exit_code: Option<u32>,
    pub elevated: bool,
    pub process_left_running: bool,
    pub verification: UninstallVerification,
    pub cleanup: CleanupReceipt,
    pub irreversible_changes: Vec<IrreversibleChange>,
}

impl UninstallReceipt {
    pub fn after_vendor(
        app: &InstalledApp,
        result: &UninstallResult,
        remaining: Option<&[InstalledApp]>,
        installation_present: Option<bool>,
    ) -> Self {
        let verification =
            UninstallVerification::observe(app, result.outcome, remaining, installation_present);
        let irreversible_changes = if matches!(
            result.outcome,
            ExitOutcome::Success | ExitOutcome::SuccessRebootRequired
        ) {
            vec![IrreversibleChange::VendorUninstaller]
        } else {
            Vec::new()
        };
        Self {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            install_location: app
                .install_location
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            outcome: result.outcome,
            exit_code: result.exit_code,
            elevated: result.elevated,
            process_left_running: result.process_left_running,
            verification,
            cleanup: CleanupReceipt::default(),
            irreversible_changes,
        }
    }

    pub fn record_backup_cleanup(
        &mut self,
        backup_id: impl Into<String>,
        quarantined_targets: usize,
        skipped_targets: usize,
    ) {
        self.cleanup.backup_id = Some(backup_id.into());
        self.cleanup.quarantined_targets = quarantined_targets;
        self.cleanup.skipped_targets = skipped_targets;
    }

    pub fn record_permanent_cleanup(&mut self, deleted_targets: usize, skipped_targets: usize) {
        self.cleanup.permanent_deleted_targets = deleted_targets;
        self.cleanup.skipped_targets = skipped_targets;
        if deleted_targets > 0 {
            self.irreversible_changes
                .push(IrreversibleChange::PermanentCleanup {
                    targets: deleted_targets,
                });
        }
    }

    pub fn record_reboot_delete(&mut self, path: impl Into<String>) {
        self.cleanup
            .recovery
            .get_or_insert_with(|| Box::new(CleanupRecoveryReceipt::default()))
            .reboot_delete_scheduled_paths
            .push(path.into());
        self.verification.state = RemovalState::RebootPending;
    }

    pub fn record_terminated_process(&mut self, summary: impl Into<String>) {
        self.cleanup
            .recovery
            .get_or_insert_with(|| Box::new(CleanupRecoveryReceipt::default()))
            .terminated_processes
            .push(summary.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppSource, InstallScope, RegistryHive, RegistryView, UninstallMode};

    fn app() -> InstalledApp {
        InstalledApp {
            id: "registry:hkcu:64:Contoso".to_string(),
            name: "Contoso Editor".to_string(),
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
        }
    }

    fn result(outcome: ExitOutcome) -> UninstallResult {
        UninstallResult {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            mode: UninstallMode::Silent,
            outcome,
            exit_code: Some(0),
            elevated: false,
            process_left_running: false,
        }
    }

    #[test]
    fn requires_registration_and_installation_to_confirm_removal() {
        let app = app();
        let removed =
            UninstallVerification::observe(&app, ExitOutcome::Success, Some(&[]), Some(false));
        assert_eq!(removed.state, RemovalState::ConfirmedRemoved);

        let still_registered = UninstallVerification::observe(
            &app,
            ExitOutcome::Success,
            Some(std::slice::from_ref(&app)),
            Some(false),
        );
        assert_eq!(still_registered.state, RemovalState::StillPresent);
        assert_eq!(still_registered.registration_present, Some(true));

        let files_remain =
            UninstallVerification::observe(&app, ExitOutcome::Success, Some(&[]), Some(true));
        assert_eq!(files_remain.state, RemovalState::StillPresent);
        assert_eq!(files_remain.installation_present, Some(true));
    }

    #[test]
    fn distinguishes_reboot_pending_and_unknown_observations() {
        let app = app();
        let reboot = UninstallVerification::observe(
            &app,
            ExitOutcome::SuccessRebootRequired,
            Some(std::slice::from_ref(&app)),
            Some(true),
        );
        assert_eq!(reboot.state, RemovalState::RebootPending);
        assert_eq!(reboot.registration_present, Some(true));

        let unknown = UninstallVerification::observe(&app, ExitOutcome::Success, None, Some(false));
        assert_eq!(unknown.state, RemovalState::Unknown);
        assert_eq!(unknown.registration_present, None);

        let unprobed_location =
            UninstallVerification::observe(&app, ExitOutcome::Success, Some(&[]), None);
        assert_eq!(unprobed_location.state, RemovalState::Unknown);
        assert_eq!(unprobed_location.installation_present, None);

        let mut without_location = app.clone();
        without_location.install_location = None;
        let no_location = UninstallVerification::observe(
            &without_location,
            ExitOutcome::Success,
            Some(&[]),
            None,
        );
        assert_eq!(no_location.state, RemovalState::ConfirmedRemoved);
    }

    #[test]
    fn rechecks_a_reboot_pending_removal_without_an_exit_outcome() {
        let app = app();
        let gone = UninstallVerification::recheck(&app.id, true, Some(&[]), Some(false));
        assert_eq!(gone.state, RemovalState::ConfirmedRemoved);

        let registered = UninstallVerification::recheck(
            &app.id,
            true,
            Some(std::slice::from_ref(&app)),
            Some(false),
        );
        assert_eq!(registered.state, RemovalState::StillPresent);

        let unobserved = UninstallVerification::recheck(&app.id, true, Some(&[]), None);
        assert_eq!(unobserved.state, RemovalState::Unknown);

        let unregistered_without_location =
            UninstallVerification::recheck(&app.id, false, Some(&[]), None);
        assert_eq!(
            unregistered_without_location.state,
            RemovalState::ConfirmedRemoved
        );
    }

    #[test]
    fn receipt_records_quarantine_and_irreversible_cleanup() {
        let mut receipt = UninstallReceipt::after_vendor(
            &app(),
            &result(ExitOutcome::Success),
            Some(&[]),
            Some(false),
        );
        assert_eq!(receipt.verification.state, RemovalState::ConfirmedRemoved);
        assert_eq!(
            receipt.install_location.as_deref(),
            Some(r"C:\Program Files\Contoso")
        );
        assert_eq!(
            receipt.irreversible_changes,
            vec![IrreversibleChange::VendorUninstaller]
        );

        receipt.record_backup_cleanup("1700000000-contoso", 3, 1);
        assert_eq!(
            receipt.cleanup.backup_id.as_deref(),
            Some("1700000000-contoso")
        );
        assert_eq!(receipt.cleanup.quarantined_targets, 3);
        assert_eq!(receipt.irreversible_changes.len(), 1);

        receipt.record_permanent_cleanup(2, 0);
        assert_eq!(receipt.cleanup.permanent_deleted_targets, 2);
        assert_eq!(
            receipt.irreversible_changes.last(),
            Some(&IrreversibleChange::PermanentCleanup { targets: 2 })
        );
    }
}
