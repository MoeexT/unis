//! Application use cases and ports for unis.
//!
//! The UI and CLI layers call this crate; it coordinates `unis-core` and
//! `unis-platform` without knowing about GPUI or command-line parsing.

pub mod appx;
pub mod backup;
pub mod diagnostics;
pub mod elevation;
pub mod history;
pub mod icons;
pub mod integration;
pub mod inventory;
pub mod leftover;
pub mod m12;
pub mod m8;
pub mod occupancy;
pub mod owner;
pub mod receipt;
pub mod self_uninstall;
pub mod settings;
pub mod uninstall;
pub mod updater;

pub use appx::open_appx_management;
pub use backup::{
    CleanupCancellation, CleanupMode, CleanupObserver, CleanupOutcome, CleanupPhase,
    CleanupProgress, NoopCleanupObserver, backup_selected_leftovers,
    backup_selected_leftovers_observed, backup_selected_leftovers_observed_with,
    backup_selected_leftovers_with, delete_backup, delete_backup_with, delete_selected_leftovers,
    delete_selected_leftovers_observed, delete_selected_leftovers_observed_with,
    delete_selected_leftovers_with, list_backups, list_backups_with, prepare_restore,
    prepare_restore_with, restore_backup, restore_backup_selected, restore_backup_selected_with,
    restore_backup_with,
};
pub use diagnostics::{
    DiagnosticReport, ICON_WORKER_FLAG, arm_graphics_startup_guard, compose_diagnostic_report,
    flush_diagnostic_logs, initialize_runtime_observability, run_icon_worker,
    save_diagnostic_report, update_diagnostic_log_level,
};
pub use elevation::{
    ELEVATED_CLEANUP_FLAG, ELEVATED_FLAG, run_elevated_cleanup_request,
    run_elevated_cleanup_request_with, run_elevated_request, run_elevated_request_with,
};
pub use history::{
    HistoryRefresh, load_history, load_history_and_recheck, load_history_and_recheck_with,
    load_history_with, recheck_pending, record_history, record_history_and_refresh,
    record_history_with, save_history, save_history_with,
};
pub use icons::{
    AppIcon, app_icon_candidates, app_icon_candidates_with, load_app_icons, load_app_icons_with,
};
pub use integration::{
    default_export_path, export_apps_to_file, open_registry_key_in_regedit,
    set_explorer_context_menu, set_user_cli_path,
};
pub use inventory::{
    installed_apps_from_all_sources, installed_apps_from_entries, installed_apps_from_sources,
    list_installed, list_installed_from, list_installed_from_all,
};
pub use leftover::{
    LeftoverPreviewSession, LeftoverScanObserver, LeftoverScanPhase, LeftoverScanProgress,
    LeftoverSnapshotSession, NoopLeftoverScanObserver, capture_after_snapshot,
    capture_after_snapshot_with, capture_leftover_session, capture_leftover_session_with,
    capture_leftover_session_with_discovery, compare_leftover_snapshots,
    evaluate_captured_leftovers, leftover_snapshot_plan, leftover_snapshot_plan_with,
    scan_global_leftovers, scan_global_leftovers_observed, scan_global_leftovers_observed_with,
    scan_global_leftovers_with, scan_leftovers, scan_leftovers_after_uninstall,
    scan_leftovers_after_uninstall_observed, scan_leftovers_after_uninstall_observed_with,
    scan_leftovers_after_uninstall_with, scan_leftovers_by_target,
    scan_leftovers_by_target_observed, scan_leftovers_by_target_observed_with,
    scan_leftovers_by_target_with, scan_leftovers_by_target_with_discovery,
    scan_leftovers_for_observation_observed, scan_leftovers_for_observation_observed_with,
    scan_leftovers_for_path, scan_leftovers_observed, scan_leftovers_observed_with,
    scan_leftovers_with, scan_leftovers_with_discovery, try_capture_leftover_session,
    try_capture_leftover_session_with, verify_selected_leftovers_observed,
    verify_selected_leftovers_observed_with,
};
pub use m8::{
    compute_app_footprint, discover_ecosystem_apps, enrich_app, evaluate_appx_removal_with,
    inspect_locking_process, launch_modify_command, load_custom_rules, plan_force_removal,
    plan_inferred_silent_uninstall, remove_appx_package_verified,
    remove_appx_package_verified_with, resolve_custom_rules_path,
    schedule_delete_on_reboot_checked, terminate_locking_process_checked,
    uninstaller_executable_path,
};
pub use m12::{
    AuxScanError, analyze_shared_runtimes, analyze_shared_runtimes_observed,
    backup_broken_ref_candidates, backup_broken_refs, clean_broken_refs,
    discover_registered_portable_apps, plan_app_slimming, register_portable_root, scan_broken_refs,
    scan_broken_refs_observed, slimming_session,
};
pub use occupancy::{
    check_occupancy, check_occupancy_with, check_selected_occupancy, check_selected_occupancy_with,
};
pub use owner::{
    list_owner_windows, lookup_owner_path, lookup_owner_path_with, lookup_owner_window,
    lookup_owner_window_with, observe_owner_path, pick_owner_window, reveal_in_explorer,
};
pub use receipt::{verify_uninstall_system, verify_uninstall_with};
pub use self_uninstall::{
    clean_self_uninstall_data, installed_inno_uninstaller, launch_inno_uninstaller,
};
pub use settings::{load_ui_settings, reset_ui_settings, save_ui_settings, system_appearance};
pub use uninstall::{
    NoopUninstallObserver, UninstallObserver, describe_uninstall_command, execute_uninstall,
    execute_uninstall_system, plan_uninstall, resolve_target,
};
pub use unis_platform::{
    BrokenRefScanObserver, BrokenRefScanPhase, BrokenRefScanProgress, EcosystemApp, EcosystemKind,
    ProcessRiskLevel, ProcessSecurityInfo, RestorePlan, RestorePlanItem, RestoreReport,
    RuntimeAnalysisObserver, RuntimeAnalysisProgress, WindowPickOutcome, WindowPickerCopy,
};
pub use unis_platform::{
    InstanceGuard, SingleInstanceOutcome, acquire_single_instance, attach_parent_console,
    has_redirection_guard, local_utc_offset_seconds, relaunch_without_redirection_guard, unix_now,
};
pub use updater::{check_for_updates, check_for_updates_with, settle_startup_update_state};

/// Errors surfaced by application use cases.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Platform(#[from] unis_platform::PlatformError),
    #[error(transparent)]
    Plan(#[from] unis_core::PlanError),
    #[error("no installed application matches {0:?}")]
    TargetNotFound(String),
    #[error("more than one installed application has that name; use the application id")]
    AmbiguousTarget,
    #[error("invalid uninstall job transition")]
    InvalidJobTransition,
    #[error("the elevated request was rejected")]
    ElevationRejected,
    #[error(
        "this per-user uninstaller requires administrator privileges; use Windows Settings to uninstall it"
    )]
    PerUserElevationRequired,
    #[error("the elevated helper produced an unexpected process outcome")]
    UnexpectedElevatedOutcome,
    #[error("elevated cleanup failed: {message}")]
    ElevatedCleanupFailed {
        deleted_targets: usize,
        skipped_targets: usize,
        message: String,
    },
    #[error("no leftovers are selected")]
    NoTargetsSelected,
    #[error("selected leftovers are in use or their occupancy could not be verified")]
    OccupancyBlocked,
    #[error(
        "permanently deleted {deleted_targets} item(s) before permanent cleanup failed ({skipped_targets} already missing): {source}"
    )]
    PermanentDeleteFailed {
        deleted_targets: usize,
        skipped_targets: usize,
        #[source]
        source: unis_platform::PlatformError,
    },
    #[error("restoring would overwrite {count} existing target(s)")]
    RestoreConflict { count: usize },
    #[error("leftover scan was cancelled during {phase}")]
    ScanCancelled {
        phase: crate::leftover::LeftoverScanPhase,
    },
}
