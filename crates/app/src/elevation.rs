//! Execute a narrowly scoped elevated uninstall request.

use std::path::Path;

use unis_core::{
    ELEVATION_PROTOCOL_VERSION, ElevatedCleanupMode, ElevatedCleanupRequest,
    ElevatedCleanupResponse, ElevationRequest, ElevationResponse, UninstallPlan,
    normalize_backup_targets,
};
use unis_platform::{
    BackupRequest, BackupRunOutcome, BackupStore, DirectDeleteOutcome, DirectDeleteStore,
    MsiProductSource, NoopProcessObserver, PlatformError, ProcessRunOutcome, ProcessRunner,
    UninstallRegistry, WindowsBackupStore, WindowsMsiProducts, WindowsProcessRunner,
    WindowsRegistry, read_cleanup_elevation_request_in, read_elevation_request_in, remove_ipc_file,
    write_cleanup_elevation_response, write_elevation_response,
};

use crate::AppError;
use crate::inventory::list_installed_from;
use crate::uninstall::process_spec;

pub const ELEVATED_FLAG: &str = "--elevated";
pub const ELEVATED_CLEANUP_FLAG: &str = "--elevated-cleanup";

pub fn run_elevated_cleanup_request(request_path: &Path) -> Result<(), AppError> {
    let root = unis_platform::ipc_directory()?;
    run_elevated_cleanup_request_with(&root, request_path, |backup_root| {
        WindowsBackupStore::new(backup_root.to_path_buf())
    })
}

pub fn run_elevated_cleanup_request_with<S>(
    ipc_root: &Path,
    request_path: &Path,
    make_store: impl FnOnce(&Path) -> S,
) -> Result<(), AppError>
where
    S: BackupStore + DirectDeleteStore,
{
    let opened = read_cleanup_elevation_request_in(ipc_root, request_path)?;
    remove_ipc_file(&opened.request_path);

    let request = opened.request;
    validate_cleanup_request(&request)?;
    let targets = normalize_backup_targets(&request.targets);
    if targets.is_empty() {
        return Err(AppError::ElevationRejected);
    }

    let store = make_store(&request.backup_root);
    let response = match request.mode {
        ElevatedCleanupMode::Backup => {
            let backup_request = BackupRequest {
                app_id: request.app_id,
                app_name: request.app_name,
                targets,
            };
            match store.backup(&backup_request) {
                Ok(BackupRunOutcome::Completed {
                    manifest,
                    skipped_targets,
                }) => ElevatedCleanupResponse::BackupCompleted {
                    manifest,
                    skipped_targets,
                },
                Ok(BackupRunOutcome::NothingToDo) => ElevatedCleanupResponse::NothingToDo,
                Ok(BackupRunOutcome::Cancelled(_)) => ElevatedCleanupResponse::Failed {
                    deleted_targets: 0,
                    skipped_targets: 0,
                    message: "backup was cancelled".to_string(),
                },
                Err(error) => ElevatedCleanupResponse::Failed {
                    deleted_targets: 0,
                    skipped_targets: 0,
                    message: error.to_string(),
                },
            }
        }
        ElevatedCleanupMode::Permanent => match store.delete_targets(&targets) {
            Ok(DirectDeleteOutcome::Completed {
                deleted_targets,
                skipped_targets,
            }) => ElevatedCleanupResponse::PermanentDeleted {
                deleted_targets,
                skipped_targets,
            },
            Ok(DirectDeleteOutcome::NothingToDo) => ElevatedCleanupResponse::NothingToDo,
            Ok(DirectDeleteOutcome::Cancelled {
                completed_targets, ..
            }) => ElevatedCleanupResponse::Failed {
                deleted_targets: completed_targets,
                skipped_targets: 0,
                message: "permanent cleanup was cancelled".to_string(),
            },
            Ok(DirectDeleteOutcome::Failed {
                deleted_targets,
                skipped_targets,
                error,
            }) => ElevatedCleanupResponse::Failed {
                deleted_targets,
                skipped_targets,
                message: error.to_string(),
            },
            Err(error) => ElevatedCleanupResponse::Failed {
                deleted_targets: 0,
                skipped_targets: 0,
                message: error.to_string(),
            },
        },
    };
    write_cleanup_elevation_response(&opened.result_path, &response)?;
    Ok(())
}

fn validate_cleanup_request(request: &ElevatedCleanupRequest) -> Result<(), AppError> {
    if request.version != ELEVATION_PROTOCOL_VERSION
        || request.targets.is_empty()
        || request.targets.len() > 4_096
        || !request.backup_root.is_absolute()
    {
        return Err(AppError::ElevationRejected);
    }
    Ok(())
}

pub fn run_elevated_request(request_path: &Path) -> Result<(), AppError> {
    let root = unis_platform::ipc_directory()?;
    run_elevated_request_with(
        &root,
        request_path,
        &WindowsRegistry,
        &WindowsMsiProducts,
        &WindowsProcessRunner,
    )
}

pub fn run_elevated_request_with(
    ipc_root: &Path,
    request_path: &Path,
    registry: &dyn UninstallRegistry,
    msi: &dyn MsiProductSource,
    runner: &dyn ProcessRunner,
) -> Result<(), AppError> {
    let opened = read_elevation_request_in(ipc_root, request_path)?;
    remove_ipc_file(&opened.request_path);

    let request = opened.request;
    validate_request(&request)?;
    let apps = list_installed_from(registry, msi)?;
    let app = apps
        .iter()
        .find(|app| app.id == request.app_id)
        .ok_or(AppError::ElevationRejected)?;
    let plan = UninstallPlan::build(app, request.mode)?;

    // A per-user uninstall entry is user-writable and must not become a
    // general-purpose elevated command runner.
    if !plan.requires_elevation {
        return Err(AppError::ElevationRejected);
    }

    let spec = process_spec(&plan);
    let mut observer = NoopProcessObserver;
    let response = match runner.run(&spec, None, &mut observer) {
        Ok(ProcessRunOutcome::Exited { exit_code }) => ElevationResponse::exited(exit_code),
        Ok(
            ProcessRunOutcome::TimedOut
            | ProcessRunOutcome::TerminatedAfterTimeout
            | ProcessRunOutcome::StoppedWaiting,
        ) => {
            return Err(AppError::UnexpectedElevatedOutcome);
        }
        Err(PlatformError::ProcessLaunch { code }) => ElevationResponse::launch_failed(Some(code)),
        Err(error) => return Err(error.into()),
    };
    write_elevation_response(&opened.result_path, &response)?;
    Ok(())
}

fn validate_request(request: &ElevationRequest) -> Result<(), AppError> {
    if request.version != unis_core::ELEVATION_PROTOCOL_VERSION
        || request.app_id.is_empty()
        || request.app_id.len() > 2048
        || request.app_id.contains('\0')
    {
        return Err(AppError::ElevationRejected);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use tempfile::tempdir;
    use unis_core::{ElevationRequest, InstallScope, RegistryHive, RegistryView, UninstallMode};
    use unis_platform::{
        MsiProduct, MsiProductSource, PlatformError, ProcessObserver, ProcessSpec, UninstallEntry,
        UninstallRegistry, create_elevation_request_in, read_elevation_response,
    };

    use super::*;

    struct FakeRegistry(Vec<UninstallEntry>);

    impl UninstallRegistry for FakeRegistry {
        fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    struct FakeMsiProducts(Vec<MsiProduct>);

    impl MsiProductSource for FakeMsiProducts {
        fn read_msi_products(&self) -> Result<Vec<MsiProduct>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    struct RecordingRunner {
        calls: RefCell<Vec<ProcessSpec>>,
    }

    impl ProcessRunner for RecordingRunner {
        fn run(
            &self,
            spec: &ProcessSpec,
            _timeout: Option<Duration>,
            _observer: &mut dyn ProcessObserver,
        ) -> Result<ProcessRunOutcome, PlatformError> {
            self.calls.borrow_mut().push(spec.clone());
            Ok(ProcessRunOutcome::Exited { exit_code: 3010 })
        }
    }

    fn entry(hive: RegistryHive, key: &str, name: &str) -> UninstallEntry {
        UninstallEntry {
            hive,
            view: RegistryView::Registry64,
            key: key.to_string(),
            display_name: name.to_string(),
            display_version: None,
            publisher: Some("Contoso".to_string()),
            install_location: None,
            display_icon: None,
            uninstall_string: Some(r#""C:\Program Files\Contoso\uninstall.exe""#.to_string()),
            quiet_uninstall_string: Some(
                r#""C:\Program Files\Contoso\uninstall.exe" /S"#.to_string(),
            ),
            estimated_size_kb: None,
            install_date: None,
            release_type: None,
            parent_key_name: None,
            system_component: false,
            windows_installer: false,
        }
    }

    fn machine_entry() -> UninstallEntry {
        entry(RegistryHive::LocalMachine, "Contoso", "Contoso App")
    }

    fn user_entry() -> UninstallEntry {
        entry(RegistryHive::CurrentUser, "Contoso", "Contoso App")
    }

    fn app_id(raw: &UninstallEntry) -> String {
        format!(
            "registry:{}:64:{}",
            if raw.hive == RegistryHive::LocalMachine {
                "hklm"
            } else {
                "hkcu"
            },
            raw.key
        )
    }

    #[test]
    fn elevated_helper_runs_machine_scope_app_and_writes_result() {
        let directory = tempdir().expect("tempdir");
        let raw = machine_entry();
        let request = ElevationRequest::uninstall(app_id(&raw), UninstallMode::Silent);
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let registry = FakeRegistry(vec![raw]);
        let msi = FakeMsiProducts(Vec::new());
        let runner = RecordingRunner {
            calls: RefCell::new(Vec::new()),
        };

        run_elevated_request_with(
            directory.path(),
            &pending.request_path,
            &registry,
            &msi,
            &runner,
        )
        .expect("helper run");

        let calls = runner.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args, ["/S"]);
        let response = read_elevation_response(&pending.result_path).expect("response");
        assert_eq!(response.exit_code, Some(3010));
        assert_eq!(response.launch_error_code, None);
        assert!(!pending.request_path.exists());
    }

    #[test]
    fn elevated_helper_rejects_per_user_entries() {
        let directory = tempdir().expect("tempdir");
        let raw = user_entry();
        let request = ElevationRequest::uninstall(app_id(&raw), UninstallMode::Interactive);
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let registry = FakeRegistry(vec![raw]);
        let msi = FakeMsiProducts(Vec::new());
        let runner = RecordingRunner {
            calls: RefCell::new(Vec::new()),
        };

        let result = run_elevated_request_with(
            directory.path(),
            &pending.request_path,
            &registry,
            &msi,
            &runner,
        );

        assert!(matches!(result, Err(AppError::ElevationRejected)));
        assert!(runner.calls.borrow().is_empty());
        assert!(!pending.result_path.exists());
    }

    #[test]
    fn elevated_helper_rejects_unknown_app_id() {
        let directory = tempdir().expect("tempdir");
        let request =
            ElevationRequest::uninstall("registry:hklm:64:Missing", UninstallMode::Silent);
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let registry = FakeRegistry(vec![machine_entry()]);
        let msi = FakeMsiProducts(Vec::new());
        let runner = RecordingRunner {
            calls: RefCell::new(Vec::new()),
        };

        let result = run_elevated_request_with(
            directory.path(),
            &pending.request_path,
            &registry,
            &msi,
            &runner,
        );

        assert!(matches!(result, Err(AppError::ElevationRejected)));
        assert!(runner.calls.borrow().is_empty());
    }

    fn msi_product(product_code: &str, scope: InstallScope) -> MsiProduct {
        MsiProduct {
            product_code: product_code.to_string(),
            display_name: "Contoso MSI".to_string(),
            version: None,
            publisher: Some("Contoso".to_string()),
            install_location: None,
            display_icon: None,
            install_date: None,
            install_scope: scope,
        }
    }

    #[test]
    fn elevated_helper_runs_machine_msi_without_registry_entry() {
        let directory = tempdir().expect("tempdir");
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let request = ElevationRequest::uninstall(
            format!("msi:{}", guid.to_ascii_lowercase()),
            UninstallMode::Silent,
        );
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let registry = FakeRegistry(Vec::new());
        let msi = FakeMsiProducts(vec![msi_product(guid, InstallScope::Machine)]);
        let runner = RecordingRunner {
            calls: RefCell::new(Vec::new()),
        };

        run_elevated_request_with(
            directory.path(),
            &pending.request_path,
            &registry,
            &msi,
            &runner,
        )
        .expect("helper run");

        let calls = runner.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, Path::new("msiexec.exe"));
        assert_eq!(calls[0].args, ["/x", guid, "/qn", "/norestart"]);
    }

    #[test]
    fn elevated_helper_rejects_per_user_msi_product() {
        let directory = tempdir().expect("tempdir");
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let request = ElevationRequest::uninstall(
            format!("msi:{}", guid.to_ascii_lowercase()),
            UninstallMode::Interactive,
        );
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let registry = FakeRegistry(Vec::new());
        let msi = FakeMsiProducts(vec![msi_product(guid, InstallScope::CurrentUser)]);
        let runner = RecordingRunner {
            calls: RefCell::new(Vec::new()),
        };

        let result = run_elevated_request_with(
            directory.path(),
            &pending.request_path,
            &registry,
            &msi,
            &runner,
        );

        assert!(matches!(result, Err(AppError::ElevationRejected)));
        assert!(runner.calls.borrow().is_empty());
        assert!(!pending.result_path.exists());
    }
}
