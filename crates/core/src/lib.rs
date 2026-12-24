//! Domain types and pure logic for unis.
//!
//! This crate does not depend on GPUI, Win32 or the rest of the workspace.

pub mod icon;
pub mod inventory;
pub mod leftover;
pub mod leftover_preview;
pub mod model;
pub mod occupancy;
pub mod snapshot;
pub mod uninstall;
pub mod uninstall_plan;
pub mod windows_path;

pub use icon::{IconLocation, expand_environment_variables, parse_icon_location};
pub use inventory::{
    AppFilter, compare_apps, parse_install_date, query_app_indices, sort_app_indices,
};
pub use leftover::{
    ClassifiedLeftover, LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport,
    LeftoverSource, LeftoverTarget, OwnershipEvidence, PathFacts, PathSnapshotRoot,
    RegistrySnapshotRoot, SnapshotPlan, SystemLocations, UNINSTALL_REGISTRY_PATH,
    build_snapshot_plan, classify_leftover, evaluate_leftover_snapshots,
};
pub use leftover_preview::{
    LeftoverCounts, LeftoverPreview, LeftoverPreviewItem, LeftoverSelection,
    LeftoverSelectionError, LeftoverSelectionSummary,
};
pub use model::{
    AppSortKey, AppSource, ExitOutcome, InstallScope, InstalledApp, JobState, RegistryHive,
    RegistryView, SortDirection, SortSpec,
};
pub use occupancy::{
    OccupancyCounts, OccupancyReport, OccupancyState, OccupancyUnknownReason, OccupierKind,
    OccupyingProcess, PathInspection, PathInspectionOutcome, TargetOccupancy, evaluate_occupancy,
    filesystem_paths_for_occupancy, normalize_processes,
};
pub use snapshot::{
    ChangedFilesystemEntry, ChangedRegistryEntry, FilesystemKind, FilesystemSnapshotEntry,
    RegistryKeyRef, RegistrySnapshotEntry, SnapshotDiff, SnapshotTimestamp, UninstallSnapshot,
    diff_snapshots, normalize_registry_path,
};
pub use uninstall::{
    MsiAction, UninstallCommand, is_product_code, parse as parse_uninstall_string,
};
pub use uninstall_plan::{
    ELEVATION_PROTOCOL_VERSION, ElevationRequest, ElevationResponse, JobTransitionError, PlanError,
    PlannedUninstallCommand, UninstallJob, UninstallMode, UninstallPlan, UninstallResult,
    classify_exit_code,
};
pub use windows_path::{NormalizedPath, WindowsPathError};
