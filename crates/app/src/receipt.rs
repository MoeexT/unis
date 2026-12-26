//! Build a verifiable uninstall receipt from independent post-exit observations.

use unis_core::{InstalledApp, UninstallReceipt, UninstallResult};
use unis_platform::{InstallationProbe, WindowsInstallationProbe};

use crate::{AppError, list_installed};

pub fn verify_uninstall_system(app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt {
    verify_uninstall_with(app, result, list_installed(), &WindowsInstallationProbe)
}

pub fn verify_uninstall_with(
    app: &InstalledApp,
    result: &UninstallResult,
    remaining: Result<Vec<InstalledApp>, AppError>,
    probe: &(impl InstallationProbe + ?Sized),
) -> UninstallReceipt {
    let remaining = remaining.ok();
    let installation_present = app
        .install_location
        .as_deref()
        .and_then(|path| probe.exists(path).ok());
    UninstallReceipt::after_vendor(app, result, remaining.as_deref(), installation_present)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use unis_core::{RemovalState, UninstallMode};
    use unis_platform::PlatformError;

    use super::*;

    struct Probe(bool);

    impl InstallationProbe for Probe {
        fn exists(&self, _path: &Path) -> Result<bool, PlatformError> {
            Ok(self.0)
        }
    }

    fn app() -> InstalledApp {
        crate::inventory::installed_apps_from_entries(Vec::new())
            .into_iter()
            .next()
            .unwrap_or_else(|| unis_core::InstalledApp {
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
                source: unis_core::AppSource::Registry {
                    hive: unis_core::RegistryHive::CurrentUser,
                    view: unis_core::RegistryView::Registry64,
                    key: "Contoso".to_string(),
                },
                install_scope: unis_core::InstallScope::CurrentUser,
                system_component: false,
                is_update: false,
            })
    }

    fn result() -> UninstallResult {
        UninstallResult {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            mode: UninstallMode::Silent,
            outcome: unis_core::ExitOutcome::Success,
            exit_code: Some(0),
            elevated: false,
            process_left_running: false,
        }
    }

    #[test]
    fn injects_registration_and_filesystem_observations() {
        let receipt = verify_uninstall_with(&app(), &result(), Ok(Vec::new()), &Probe(false));
        assert_eq!(receipt.verification.state, RemovalState::ConfirmedRemoved);
        assert_eq!(receipt.verification.registration_present, Some(false));
        assert_eq!(receipt.verification.installation_present, Some(false));

        let receipt = verify_uninstall_with(
            &app(),
            &result(),
            Err(AppError::TargetNotFound("inventory".to_string())),
            &Probe(false),
        );
        assert_eq!(receipt.verification.state, RemovalState::Unknown);
        assert_eq!(receipt.verification.registration_present, None);
    }
}
