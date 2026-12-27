//! Pure uninstall planning, job transitions and exit-code classification.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{AppSource, ExitOutcome, InstallScope, InstalledApp, JobState, RegistryHive};
use crate::uninstall::{self, UninstallCommand, is_product_code};

pub const ELEVATION_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UninstallMode {
    Interactive,
    Silent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlannedUninstallCommand {
    Msi { product_code: String },
    Exe { program: String, args: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallPlan {
    pub app_id: String,
    pub app_name: String,
    pub mode: UninstallMode,
    pub command: PlannedUninstallCommand,
    pub requires_elevation: bool,
}

impl UninstallPlan {
    pub fn build(app: &InstalledApp, mode: UninstallMode) -> Result<Self, PlanError> {
        if matches!(app.source, AppSource::Appx { .. }) {
            return Err(PlanError::AppxManagedInWindowsSettings);
        }
        let source_product_code = match &app.source {
            AppSource::Msi { product_code } => Some(product_code.as_str()),
            AppSource::Registry { .. } | AppSource::Appx { .. } => None,
        };

        let command = if let Some(product_code) = source_product_code {
            if !is_product_code(product_code) {
                return Err(PlanError::InvalidMsiProductCode);
            }
            PlannedUninstallCommand::Msi {
                product_code: product_code.to_string(),
            }
        } else {
            let line = select_command_line(app, mode)?;
            command_from_line(line)?
        };

        Ok(Self {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            mode,
            command,
            requires_elevation: requires_elevation(app),
        })
    }
}

fn requires_elevation(app: &InstalledApp) -> bool {
    match (&app.source, app.install_scope) {
        (AppSource::Registry { hive, .. }, _) => *hive == RegistryHive::LocalMachine,
        (AppSource::Msi { .. }, scope) => scope == InstallScope::Machine,
        (AppSource::Appx { .. }, _) => false,
    }
}

fn select_command_line(app: &InstalledApp, mode: UninstallMode) -> Result<&str, PlanError> {
    match mode {
        UninstallMode::Interactive => app
            .uninstall_string
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or(PlanError::NoUninstallCommand),
        UninstallMode::Silent => {
            if let Some(line) = app
                .quiet_uninstall_string
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                Ok(line)
            } else if app
                .uninstall_string
                .as_deref()
                .and_then(uninstall::parse)
                .and_then(|command| command.product_code().map(str::to_string))
                .is_some()
            {
                Ok(app.uninstall_string.as_deref().unwrap_or_default())
            } else {
                Err(PlanError::SilentUninstallUnsupported)
            }
        }
    }
}

fn command_from_line(line: &str) -> Result<PlannedUninstallCommand, PlanError> {
    let parsed = uninstall::parse(line).ok_or(PlanError::NoUninstallCommand)?;
    match parsed {
        UninstallCommand::Msi { target, .. } => {
            let Some(target) = target else {
                return Err(PlanError::UnsupportedMsiTarget);
            };
            if is_product_code(&target) {
                return Ok(PlannedUninstallCommand::Msi {
                    product_code: target,
                });
            }
            Err(PlanError::UnsupportedMsiTarget)
        }
        UninstallCommand::Exe { program, args } => {
            Ok(PlannedUninstallCommand::Exe { program, args })
        }
    }
}

pub fn classify_exit_code(code: u32) -> ExitOutcome {
    match code {
        0 => ExitOutcome::Success,
        1641 | 3010 => ExitOutcome::SuccessRebootRequired,
        1602 => ExitOutcome::UserCancelled,
        _ => ExitOutcome::Failed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallResult {
    pub app_id: String,
    pub app_name: String,
    pub mode: UninstallMode,
    pub outcome: ExitOutcome,
    pub exit_code: Option<u32>,
    pub elevated: bool,
    pub process_left_running: bool,
}

impl UninstallResult {
    pub fn cancelled_before_start(plan: &UninstallPlan) -> Self {
        Self {
            app_id: plan.app_id.clone(),
            app_name: plan.app_name.clone(),
            mode: plan.mode,
            outcome: ExitOutcome::UserCancelled,
            exit_code: None,
            elevated: false,
            process_left_running: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    NoUninstallCommand,
    InvalidMsiProductCode,
    SilentUninstallUnsupported,
    UnsupportedMsiTarget,
    AppxManagedInWindowsSettings,
}

impl fmt::Display for PlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoUninstallCommand => "the application has no usable uninstall command",
            Self::InvalidMsiProductCode => "the MSI product code is invalid",
            Self::SilentUninstallUnsupported => {
                "the application has no known silent uninstall command"
            }
            Self::UnsupportedMsiTarget => {
                "the MSI command does not identify a product code that can be uninstalled safely"
            }
            Self::AppxManagedInWindowsSettings => {
                "Microsoft Store and MSIX apps are managed in Windows Settings"
            }
        })
    }
}

impl std::error::Error for PlanError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevationRequest {
    pub version: u32,
    pub app_id: String,
    pub mode: UninstallMode,
}

impl ElevationRequest {
    pub fn uninstall(app_id: impl Into<String>, mode: UninstallMode) -> Self {
        Self {
            version: ELEVATION_PROTOCOL_VERSION,
            app_id: app_id.into(),
            mode,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevationResponse {
    pub exit_code: Option<u32>,
    pub launch_error_code: Option<u32>,
}

impl ElevationResponse {
    pub fn exited(code: u32) -> Self {
        Self {
            exit_code: Some(code),
            launch_error_code: None,
        }
    }

    pub fn launch_failed(code: Option<u32>) -> Self {
        Self {
            exit_code: None,
            launch_error_code: Some(code.unwrap_or(1)),
        }
    }

    pub fn is_valid(self) -> bool {
        matches!(
            (self.exit_code, self.launch_error_code),
            (Some(_), None) | (None, Some(_))
        )
    }
}

/// Whether an elevated cleanup helper backs up targets into quarantine or
/// permanently removes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElevatedCleanupMode {
    Backup,
    Permanent,
}

/// Allow-listed request sent to the one-shot elevated cleanup helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElevatedCleanupRequest {
    pub version: u32,
    pub mode: ElevatedCleanupMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    pub backup_root: std::path::PathBuf,
    pub targets: Vec<crate::LeftoverTarget>,
}

/// Structured result written back by the one-shot elevated cleanup helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ElevatedCleanupResponse {
    BackupCompleted {
        manifest: crate::BackupManifest,
        skipped_targets: usize,
    },
    PermanentDeleted {
        deleted_targets: usize,
        skipped_targets: usize,
    },
    NothingToDo,
    Failed {
        deleted_targets: usize,
        skipped_targets: usize,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobTransitionError {
    from: JobState,
    to: JobState,
}

impl fmt::Display for JobTransitionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid uninstall job transition from {:?} to {:?}",
            self.from, self.to
        )
    }
}

impl std::error::Error for JobTransitionError {}

#[derive(Debug, Clone)]
pub struct UninstallJob {
    state: JobState,
}

impl UninstallJob {
    pub fn new() -> Self {
        Self {
            state: JobState::Queued,
        }
    }

    pub fn state(&self) -> JobState {
        self.state
    }

    pub fn transition(&mut self, next: JobState) -> Result<(), JobTransitionError> {
        let allowed = matches!(
            (self.state, next),
            (JobState::Queued, JobState::Preparing)
                | (JobState::Preparing, JobState::Running | JobState::Elevating)
                | (JobState::Preparing, JobState::Failed | JobState::Cancelled)
                | (
                    JobState::Elevating,
                    JobState::Running | JobState::Failed | JobState::Cancelled
                )
                | (
                    JobState::Running,
                    JobState::WaitingExit | JobState::Failed | JobState::Cancelled
                )
                | (
                    JobState::WaitingExit,
                    JobState::Succeeded | JobState::Failed | JobState::Cancelled
                )
        );
        if !allowed {
            return Err(JobTransitionError {
                from: self.state,
                to: next,
            });
        }
        self.state = next;
        Ok(())
    }
}

impl Default for UninstallJob {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn app(source: AppSource, scope: InstallScope) -> InstalledApp {
        InstalledApp {
            id: "registry:hklm:64:Contoso".to_string(),
            name: "Contoso App".to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
            display_icon: None,
            uninstall_string: Some(r#""C:\Program Files\Contoso\uninstall.exe""#.to_string()),
            quiet_uninstall_string: Some(
                r#""C:\Program Files\Contoso\uninstall.exe" /S"#.to_string(),
            ),
            estimated_size_kb: Some(1024),
            install_date: None,
            source,
            install_scope: scope,
            system_component: false,
            is_update: false,
        }
    }

    fn product_code() -> String {
        "{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_string()
    }

    #[test]
    fn builds_interactive_exe_plan() {
        let app = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::Machine,
        );

        let plan = UninstallPlan::build(&app, UninstallMode::Interactive).expect("plan");

        assert!(plan.requires_elevation);
        assert_eq!(
            plan.command,
            PlannedUninstallCommand::Exe {
                program: r"C:\Program Files\Contoso\uninstall.exe".to_string(),
                args: vec![],
            }
        );
    }

    #[test]
    fn builds_silent_exe_plan_from_quiet_command() {
        let app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::CurrentUser,
        );

        let plan = UninstallPlan::build(&app, UninstallMode::Silent).expect("plan");

        assert!(!plan.requires_elevation);
        assert_eq!(
            plan.command,
            PlannedUninstallCommand::Exe {
                program: r"C:\Program Files\Contoso\uninstall.exe".to_string(),
                args: vec!["/S".to_string()],
            }
        );
    }

    #[test]
    fn builds_msi_plan_from_source_scope() {
        let machine = app(
            AppSource::Msi {
                product_code: product_code(),
            },
            InstallScope::Machine,
        );
        let plan = UninstallPlan::build(&machine, UninstallMode::Silent).expect("plan");
        assert!(plan.requires_elevation);
        assert_eq!(
            plan.command,
            PlannedUninstallCommand::Msi {
                product_code: product_code(),
            }
        );

        let user = app(
            AppSource::Msi {
                product_code: product_code(),
            },
            InstallScope::CurrentUser,
        );
        let plan = UninstallPlan::build(&user, UninstallMode::Interactive).expect("plan");
        assert!(!plan.requires_elevation);
    }

    #[test]
    fn converts_msiexec_install_string_into_uninstall_plan() {
        let mut app = app(
            AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::Machine,
        );
        app.uninstall_string = Some(format!("MsiExec.exe /I{}", product_code()));
        app.quiet_uninstall_string = None;

        let plan = UninstallPlan::build(&app, UninstallMode::Silent).expect("plan");

        assert_eq!(
            plan.command,
            PlannedUninstallCommand::Msi {
                product_code: product_code(),
            }
        );
    }

    #[test]
    fn rejects_silent_exe_without_quiet_command() {
        let mut app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::CurrentUser,
        );
        app.quiet_uninstall_string = None;

        assert_eq!(
            UninstallPlan::build(&app, UninstallMode::Silent),
            Err(PlanError::SilentUninstallUnsupported)
        );
    }

    #[test]
    fn rejects_msi_package_install_target() {
        let mut app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::CurrentUser,
        );
        app.uninstall_string = Some(r#"msiexec /I "C:\Temp\Contoso.msi""#.to_string());

        assert_eq!(
            UninstallPlan::build(&app, UninstallMode::Interactive),
            Err(PlanError::UnsupportedMsiTarget)
        );
    }

    #[test]
    fn rejects_missing_uninstall_command() {
        let mut app = app(
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: crate::RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            InstallScope::CurrentUser,
        );
        app.uninstall_string = None;
        app.quiet_uninstall_string = None;

        assert_eq!(
            UninstallPlan::build(&app, UninstallMode::Interactive),
            Err(PlanError::NoUninstallCommand)
        );
    }

    #[test]
    fn classifies_known_exit_codes() {
        assert_eq!(classify_exit_code(0), ExitOutcome::Success);
        assert_eq!(classify_exit_code(3010), ExitOutcome::SuccessRebootRequired);
        assert_eq!(classify_exit_code(1641), ExitOutcome::SuccessRebootRequired);
        assert_eq!(classify_exit_code(1602), ExitOutcome::UserCancelled);
        assert_eq!(classify_exit_code(1603), ExitOutcome::Failed);
        assert_eq!(classify_exit_code(42), ExitOutcome::Failed);
    }

    #[test]
    fn appx_packages_are_managed_in_windows_settings() {
        let mut store_app = app(
            AppSource::Appx {
                family_name: "Contoso.Notes_8wekyb3d8bbwe".to_string(),
                full_name: "Contoso.Notes_2.4.1.0_x64__8wekyb3d8bbwe".to_string(),
            },
            InstallScope::CurrentUser,
        );
        store_app.id = "appx:Contoso.Notes_8wekyb3d8bbwe".to_string();
        store_app.uninstall_string = None;
        store_app.quiet_uninstall_string = None;

        assert_eq!(
            UninstallPlan::build(&store_app, UninstallMode::Interactive),
            Err(PlanError::AppxManagedInWindowsSettings)
        );
        assert_eq!(
            UninstallPlan::build(&store_app, UninstallMode::Silent),
            Err(PlanError::AppxManagedInWindowsSettings)
        );
    }

    #[test]
    fn enforces_job_state_transitions() {
        let mut job = UninstallJob::new();
        assert_eq!(job.state(), JobState::Queued);
        job.transition(JobState::Preparing).expect("preparing");
        job.transition(JobState::Elevating).expect("elevating");
        job.transition(JobState::Running).expect("running");
        job.transition(JobState::WaitingExit).expect("waiting");
        job.transition(JobState::Succeeded).expect("succeeded");
        assert!(job.transition(JobState::Running).is_err());
    }
}
