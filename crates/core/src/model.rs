//! Core domain types shared by the platform, application and UI layers.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// One installed application discovered from the registry or MSI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    /// Stable identifier within a snapshot, e.g. `registry:hklm:64:<key>`,
    /// `msi:{product-code}`, or `appx:<package-family-name>`.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub publisher: Option<String>,
    pub install_location: Option<PathBuf>,
    pub display_icon: Option<String>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub estimated_size_kb: Option<u64>,
    pub install_date: Option<String>,
    pub source: AppSource,
    pub install_scope: InstallScope,
    pub system_component: bool,
    pub is_update: bool,
}

/// Field used to order the installed-application list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppSortKey {
    #[default]
    Name,
    Publisher,
    Version,
    Size,
    InstallDate,
    Scope,
}

/// Direction of the installed-application sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

/// Sort field together with its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SortSpec {
    pub key: AppSortKey,
    pub direction: SortDirection,
}

impl SortSpec {
    pub const fn new(key: AppSortKey, direction: SortDirection) -> Self {
        Self { key, direction }
    }
}

/// Whether the application is registered for one user or for the whole machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallScope {
    CurrentUser,
    Machine,
}

/// Where an installed application entry came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppSource {
    Registry {
        hive: RegistryHive,
        view: RegistryView,
        key: String,
    },
    Msi {
        product_code: String,
    },
    /// A current-user AppX/MSIX package managed through Windows Settings.
    Appx {
        family_name: String,
        full_name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RegistryHive {
    CurrentUser,
    LocalMachine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RegistryView {
    Registry64,
    Registry32,
}

/// State of an uninstall or cleanup job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Preparing,
    Elevating,
    Running,
    WaitingExit,
    Succeeded,
    Failed,
    Cancelled,
}

/// Exit classification for an uninstall command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitOutcome {
    Success,
    SuccessRebootRequired,
    UserCancelled,
    WaitCancelled,
    Failed,
    TimedOut,
}
