//! Windows platform bindings for unis.
//!
//! Every Win32/WinRT call lives here. On non-Windows targets the crate exposes
//! only `PlatformError::Unsupported` so shared crates can still be checked.

pub mod appearance;
pub mod appx;
pub mod backup;
pub mod broken_refs;
pub mod crash;
pub mod discovery;
pub mod ecosystems;
pub mod elevation;
pub mod fingerprint;
pub mod history;
pub mod host;
pub mod icons;
pub mod integration;
pub mod locations;
pub mod logging;
pub mod msi;
pub mod occupancy;
pub mod owner;
pub mod pe_info;
pub mod picker;
pub mod portable;
pub mod process;
pub mod process_control;
pub mod registry;
pub mod resilience;
pub mod runtime_advisor;
pub mod self_uninstall;
pub mod settings;
pub mod shortcut;
pub mod sizing;
pub mod snapshot;
pub mod time;
pub mod updater;
pub mod verification;

pub use backup::{
    BackupCancellation, BackupLimits, BackupObserver, BackupPhase, BackupProgress, BackupRequest,
    BackupRunOutcome, BackupStore, DirectDeleteObserver, DirectDeleteOutcome, DirectDeleteProgress,
    DirectDeleteStore, NoopBackupObserver, NoopDirectDeleteObserver, RestorePlan, RestorePlanItem,
    RestoreReport, WindowsBackupStore, backup_root_with, default_backup_root,
};
pub use broken_refs::{
    BrokenRefScanObserver, BrokenRefScanPhase, BrokenRefScanProgress, NoopBrokenRefScanObserver,
    classify_volume_disposition, load_broken_ref_backup, read_broken_user_path,
    remove_broken_user_path_entry, save_broken_ref_backup, scan_broken_references,
    scan_broken_references_observed, write_broken_user_path,
};
pub use crash::{install_crash_handlers, record_crash_summary};
pub use discovery::{
    LeftoverDiscoveryObserver, LeftoverLocationDiscovery, NoopLeftoverDiscoveryObserver,
    RegistryDiscoveryProgress, WindowsLeftoverLocationDiscovery,
};
pub use ecosystems::{
    EcosystemApp, EcosystemKind, discover_all_ecosystem_apps, discover_epic_apps,
    discover_scoop_apps, discover_steam_apps, discover_winget_portable_apps,
};
pub use elevation::{
    CleanupElevationBroker, ElevatedRunOutcome, ElevationBroker, OpenedCleanupElevationRequest,
    PendingElevationFiles, WindowsCleanupElevationBroker, WindowsElevationBroker,
    create_cleanup_elevation_request, create_cleanup_elevation_request_in,
    create_elevation_request, create_elevation_request_in, ipc_directory,
    is_current_process_elevated, read_cleanup_elevation_request_in,
    read_cleanup_elevation_response, read_elevation_request, read_elevation_request_in,
    read_elevation_response, remove_ipc_file, result_path_for, write_cleanup_elevation_response,
    write_elevation_response,
};
pub use fingerprint::{fingerprint_installer_file, verify_authenticode_signature};
pub use history::{FileHistoryStore, HistoryStore, default_history_path, history_path_with};
pub use host::{
    InstanceGuard, SingleInstanceOutcome, acquire_single_instance, attach_parent_console,
    has_redirection_guard, relaunch_without_redirection_guard,
};
pub use icons::{
    FileIconCache, IconCache, IconExtractor, IconImage, WindowsIconExtractor,
    default_icon_cache_dir, icon_cache_dir_with,
};
pub use integration::{
    add_dir_to_path_value, clean_user_integrations, open_registry_key_in_regedit,
    path_contains_dir, remove_dir_from_path_value, set_explorer_context_menu, set_user_cli_path,
};
pub use locations::current_system_locations;
pub use logging::{
    MAX_LOG_FILE_BYTES, close_log_handle, default_log_dir, flush_logs, init_file_logger,
    log_message, read_recent_logs, set_log_level,
};
pub use msi::{MsiProduct, MsiProductSource, WindowsMsiProducts};
pub use occupancy::{OccupancyChecker, OccupancyLimits, WindowsOccupancyChecker};
pub use owner::{PathObservation, list_owner_windows, observe_path};
pub use pe_info::{query_parent_process, read_pe_version_info, reveal_in_explorer};
pub use picker::{WindowPickOutcome, WindowPickerCopy, pick_window_interactive};
pub use portable::discover_portable_apps;
pub use process::{
    NoopProcessObserver, ProcessObserver, ProcessRunOutcome, ProcessRunner, ProcessSpec,
    TimeoutDecision, WindowsProcessRunner,
};
pub use process_control::{
    ProcessRiskLevel, ProcessSecurityInfo, inspect_process_security, schedule_delete_on_reboot,
    terminate_locking_process,
};
pub use registry::{
    RegistryExtraMetadata, UninstallEntry, UninstallRegistry, WindowsRegistry,
    read_uninstall_extra_metadata,
};
pub use resilience::{
    GraphicsStartupGuard, SelfHealReport, apply_software_rendering_env,
    recover_stale_runtime_artifacts,
};
pub use runtime_advisor::{
    NoopRuntimeAnalysisObserver, RuntimeAnalysisObserver, RuntimeAnalysisProgress,
    analyze_installed_runtimes, analyze_installed_runtimes_observed,
    scan_app_folder_for_runtime_refs,
};
pub use self_uninstall::{
    SelfUninstallReport, SelfUninstallTargets, clean_self_data, default_self_uninstall_targets,
    find_inno_uninstaller, installed_inno_uninstaller, launch_inno_uninstaller,
    self_uninstall_targets_with,
};
pub use settings::{FileSettingsStore, SettingsStore, default_settings_path, settings_path_with};
pub use shortcut::{discover_shortcuts_observed, is_shortcut_file, resolve_shortcut};
pub use sizing::{
    DirectorySizeResult, SizeLimits, calculate_app_footprint, calculate_directory_size,
};
pub use snapshot::{
    NoopSnapshotObserver, SnapshotLimits, SnapshotObserver, SnapshotPhase, SnapshotProgress,
    SnapshotSource, WindowsSnapshotSource,
};
pub use time::{local_utc_offset_seconds, unix_now};
pub use updater::{
    RingEd25519Verifier, UpdateTransport, WinHttpUpdateTransport, apply_atomic_update_swap,
    fetch_manifest_bytes, settle_pending_update,
};
pub use verification::{InstallationProbe, WindowsInstallationProbe};

/// Whether this build targets Windows.
pub const IS_WINDOWS: bool = cfg!(target_os = "windows");

/// Error returned by platform operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("this operation requires Windows")]
    Unsupported,
    #[error("registry read failed for {key} (Windows error {code})")]
    Registry { key: String, code: u32 },
    #[error("MSI {operation} failed (Windows error {code})")]
    Msi { operation: &'static str, code: u32 },
    #[error("MSI property {property} exceeds the supported size")]
    MsiPropertyTooLarge { property: &'static str },
    #[error("process could not be started (Windows error {code})")]
    ProcessLaunch { code: u32 },
    #[error("the uninstaller requires administrator privileges")]
    ElevationRequired,
    #[error("elevation was cancelled")]
    ElevationCancelled,
    #[error("waiting for the process failed (Windows error {code})")]
    ProcessWait { code: u32 },
    #[error("the process cannot be terminated (Windows error {code})")]
    ProcessTerminate { code: u32 },
    #[error("the uninstaller path is not an absolute executable path")]
    InvalidProgram,
    #[error("the elevation helper failed with exit code {code}")]
    ElevationHelperFailed { code: u32 },
    #[error("the elevation helper returned an invalid response")]
    InvalidElevationResponse,
    #[error("IPC error: {reason}")]
    Ipc { reason: &'static str },
    #[error("update server returned HTTP {status}")]
    UpdateHttp { status: u16 },
    #[error("no icon could be extracted from the file")]
    IconNotFound,
    #[error("icon extraction failed (Windows error {code})")]
    IconExtract { code: u32 },
    #[error("the icon data could not be decoded")]
    IconDecode,
    #[error("the extracted icon has an invalid size or pixel buffer")]
    IconInvalid,
    #[error("the icon cache could not be read or written")]
    IconCache,
    #[error("the snapshot could not read the filesystem")]
    SnapshotIo,
    #[error("the snapshot exceeded its safety limit")]
    SnapshotTooLarge,
    #[error("leftover locations could not be read")]
    LeftoverDiscoveryIo,
    #[error("the read-only scan was cancelled")]
    ScanCancelled,
    #[error("a snapshot root is invalid or too broad")]
    SnapshotInvalidRoot,
    #[error("the snapshot contained data that could not be decoded safely")]
    SnapshotInvalidData,
    #[error("the backup root is unavailable or invalid")]
    BackupRootUnavailable,
    #[error("the backup request is invalid")]
    BackupInvalidRequest,
    #[error("the backup target is invalid, protected, or contains a reparse point")]
    BackupUnsafeTarget,
    #[error("the requested backup was not found")]
    BackupNotFound,
    #[error("the backup manifest is invalid")]
    BackupInvalidManifest,
    #[error("the backup payload is missing or corrupt")]
    BackupCorrupt,
    #[error("restoring would overwrite an existing target")]
    BackupTargetExists,
    #[error("the backup exceeded its safety limit")]
    BackupTooLarge,
    #[error("reading or writing a backup failed")]
    BackupIo,
    #[error("administrator privileges are required to modify one or more selected targets")]
    AccessDenied,
    #[error("removing one or more selected targets failed")]
    CleanupIo,
    #[error("the backup was cancelled")]
    BackupCancelled,
    #[error("a backup could not be rolled back completely; its staging directory was preserved")]
    BackupRollbackIncomplete,
    #[error("registry backup or restore failed (Windows error {code})")]
    BackupRegistry { code: u32 },
    #[error("the settings location is unavailable or invalid")]
    SettingsUnavailable,
    #[error("reading or writing settings failed")]
    SettingsIo,
    #[error("the history location is unavailable or invalid")]
    HistoryUnavailable,
    #[error("reading or writing history failed")]
    HistoryIo,
    #[error("the file or folder could not be inspected")]
    OwnerLookupPath,
    #[error("open windows could not be listed")]
    OwnerLookupWindows,
    #[error("AppX/MSIX packages could not be enumerated")]
    AppxEnumeration,
    #[error("Windows Settings could not be opened")]
    OpenSettingsFailed,
    #[error("the unis application data locations are unavailable or invalid")]
    SelfUninstallUnavailable,
    #[error("removing unis application data failed")]
    SelfUninstallIo,
    #[error("checking the application installation state failed")]
    VerificationIo,
}

#[cfg(windows)]
pub(crate) fn windows_error_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        code & 0xFFFF
    } else {
        code
    }
}
pub use appearance::{current_system_appearance, material_capabilities};
pub use appx::{
    AppxPackageRemover, AppxPackageSource, WindowsAppxPackages, open_apps_and_features_settings,
};
