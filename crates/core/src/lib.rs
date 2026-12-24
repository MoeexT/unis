//! Domain types and pure logic for unis.
//!
//! This crate does not depend on GPUI, Win32 or the rest of the workspace.

pub mod icon;
pub mod inventory;
pub mod model;
pub mod uninstall;
pub mod uninstall_plan;

pub use icon::{IconLocation, expand_environment_variables, parse_icon_location};
pub use inventory::{
    AppFilter, compare_apps, parse_install_date, query_app_indices, sort_app_indices,
};
pub use model::{
    AppSortKey, AppSource, ExitOutcome, InstallScope, InstalledApp, JobState, RegistryHive,
    RegistryView, SortDirection, SortSpec,
};
pub use uninstall::{
    MsiAction, UninstallCommand, is_product_code, parse as parse_uninstall_string,
};
pub use uninstall_plan::{
    ELEVATION_PROTOCOL_VERSION, ElevationRequest, ElevationResponse, JobTransitionError, PlanError,
    PlannedUninstallCommand, UninstallJob, UninstallMode, UninstallPlan, UninstallResult,
    classify_exit_code,
};
