//! Domain types and pure logic for unis.
//!
//! This crate does not depend on GPUI, Win32 or the rest of the workspace.

pub mod model;
pub mod uninstall;
pub mod uninstall_plan;

pub use model::{
    AppSource, ExitOutcome, InstallScope, InstalledApp, JobState, RegistryHive, RegistryView,
};
pub use uninstall::{
    MsiAction, UninstallCommand, is_product_code, parse as parse_uninstall_string,
};
pub use uninstall_plan::{
    ELEVATION_PROTOCOL_VERSION, ElevationRequest, ElevationResponse, JobTransitionError, PlanError,
    PlannedUninstallCommand, UninstallJob, UninstallMode, UninstallPlan, UninstallResult,
    classify_exit_code,
};
