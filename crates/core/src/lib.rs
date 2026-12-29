//! Domain types and pure logic for unis.
//!
//! This crate does not depend on GPUI, Win32 or the rest of the workspace.

pub mod appearance;
pub mod appx;
pub mod backup;
pub mod broken_refs;
pub mod build_info;
pub mod export;
pub mod fingerprint;
pub mod hash;
pub mod high_risk;
pub mod history;
pub mod icon;
pub mod intelligence;
pub mod inventory;
pub mod leftover;
pub mod leftover_preview;
pub mod migrations;
pub mod model;
pub mod occupancy;
pub mod owner;
pub mod portable;
pub mod receipt;
pub mod runtime_advisor;
pub mod scrub;
pub mod semantic;
pub mod settings;
pub mod slimming;
pub mod snapshot;
pub mod uninstall;
pub mod uninstall_plan;
pub mod updater;
pub mod windows_path;

pub use appearance::{
    AccentPreference, AccentPreset, AppearanceSettings, BasePalettePreference, BasePalettePreset,
    ColorHex, EffectiveMotion, EffectiveWindowMaterial, MaterialCapabilities,
    MaterialUnavailableReason, MotionPreference, Palette, ResolvedAppearance, ResolvedTheme, Rgb,
    SurfacePattern, SystemAppearance, SystemHighContrastColors, SystemTheme, ThemePreference,
    WindowMaterialPreference, material_unavailable_reason, mica_unavailable_reason,
};
pub use appx::{AppxPackage, installed_app_from_appx, installed_apps_from_appx};
pub use backup::{
    BACKUP_MANIFEST_FILE, BACKUP_MANIFEST_VERSION, BackupEntry, BackupFileKind, BackupManifest,
    BackupPayload, BackupSummary, ManifestError, RegistryKeyBackup, RegistryValueBackup,
    RegistryValueRecord, TreeItem, directory_tree_digest, is_valid_backup_id, is_valid_sha256_hex,
    is_valid_stored_path, normalize_backup_targets, render_registry_key_export,
    render_registry_value_export, validate_backup_target, validate_manifest,
};
pub use broken_refs::{
    BrokenRefBackupSnapshot, BrokenRefCandidate, BrokenRefCleanupOutcome, BrokenRefKind,
    BrokenRefObservation, BrokenRefSweepReport, VolumeDisposition, evaluate_broken_ref_candidates,
    extract_command_executable, has_unresolved_environment_reference, parse_firewall_rule_app_path,
};
pub use export::{ExportFormat, export_apps_csv, export_apps_json};
pub use fingerprint::{
    FingerprintConfidence, InstallerEngine, SilentHint, fingerprint_pe_bytes,
    verify_inferred_silent_args,
};
pub use hash::{Sha256, hex_encode, sha256, sha256_hex};
pub use high_risk::{
    AppxRemovalImpact, BrokenEntryReason, BrokenEntryStatus, ForceRemovalItem, ForceRemovalPlan,
    RiskTier, build_force_removal_plan, classify_path_risk, detect_broken_entry,
    evaluate_appx_removal, is_hard_forbidden_path,
};
pub use history::{
    HISTORY_VERSION, HistoryEntry, HistoryKind, MAX_HISTORY_ENTRIES, OperationHistory,
    PendingRecheck,
};
pub use icon::{IconLocation, expand_environment_variables, parse_icon_location};
pub use intelligence::{
    AppEnrichment, AuthenticodeStatus, CUSTOM_RULES_SCHEMA_VERSION, CohortClue, CustomRule,
    CustomRulesFile, InstallCohortHint, PermissionDeniedRecovery, ReappearedApp,
    detect_install_cohorts, detect_reappeared_apps, filter_excluded_candidates,
    parse_custom_rules_json,
};
pub use inventory::{
    AppCategory, AppFilter, LARGE_APP_MIN_KB, QuickFilter, compare_apps, parse_install_date,
    parse_registry_app_id, query_app_indices, registry_key_display_path, sort_app_indices,
};
pub use leftover::{
    AppScanIdentity, ClassifiedLeftover, DiscoveredScheduledTask, DiscoveredShortcut,
    GLOBAL_SCAN_APP_ID, GLOBAL_SCAN_APP_NAME, LeftoverCandidate, LeftoverClass, LeftoverReason,
    LeftoverReport, LeftoverSource, LeftoverTarget, OwnershipEvidence, ParsedTaskAction, PathFacts,
    PathSnapshotRoot, RegistryScanCandidate, RegistrySnapshotRoot, RegistryValueSnapshotRoot,
    SnapshotPlan, SystemLocations, UNINSTALL_REGISTRY_PATH, build_global_scan_plan,
    build_name_scan_plan, build_observation_scan_plan, build_registry_scan_plan,
    build_snapshot_plan, build_verification_plan, classify_leftover, evaluate_leftover_plan,
    evaluate_leftover_snapshots, extend_plan_with_discovered_paths,
    extend_plan_with_discovered_registry, extend_plan_with_discovered_registry_checked,
    extend_plan_with_discovered_shortcuts, extend_plan_with_discovered_software_keys,
    extend_plan_with_discovered_tasks, extract_app_scan_identity, extract_name_scan_identity,
    extract_observation_scan_identity, extract_task_exec_commands, global_scan_roots,
    is_filesystem_container_ignored, is_protected_microsoft_software_child,
    is_software_container_ignored, matches_product_name, matches_vendor_name,
    scan_global_search_terms, scan_search_terms, scan_search_terms_for_identity,
    scheduled_tasks_root, select_global_scan_names, shortcut_discovery_roots,
    targeted_discovery_roots, task_action_references_anchors,
};
pub use leftover_preview::{
    CleanupDecision, CleanupDecisionGroups, CleanupDecisionSection, CleanupImpact,
    InferredAppGroup, LeftoverCounts, LeftoverPreview, LeftoverPreviewItem, LeftoverSelection,
    LeftoverSelectionError, LeftoverSelectionSummary,
};
pub use migrations::{
    MigrationOutcome, migrate_backup_manifest_json, migrate_history_json, migrate_settings_json,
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
pub use owner::{
    OwnerMatch, OwnerObservation, OwnerWindow, OwnershipLookup, ParentProcessInfo, PeVersionInfo,
    ShortcutInfo, is_system_host_observation, is_system_host_path, lookup_ownership,
};
pub use portable::{
    PortableAppEntry, is_protected_portable_container, is_safe_portable_child_target,
    validate_portable_root_registration,
};
pub use receipt::{
    CleanupReceipt, CleanupRecoveryReceipt, IrreversibleChange, RemovalState, UninstallReceipt,
    UninstallVerification,
};
pub use runtime_advisor::{
    RUNTIME_STATIC_DISCLAIMER, RuntimeAdvisory, RuntimeAdvisoryStatus, RuntimeFamily,
    build_runtime_advisories, classify_imported_dll, classify_installed_runtime_name,
    parse_pe_imported_dlls, parse_runtimeconfig_json,
};
pub use scrub::{ScrubContext, scrub_sensitive_text};
pub use semantic::{
    DiskFootprintBreakdown, SemanticCategory, classify_semantic_path, classify_semantic_target,
};
pub use settings::{
    AppLanguage, BACKUP_RETENTION_DEFAULT_DAYS, BACKUP_WARN_DEFAULT_MB, ColumnWidths,
    DETAILS_PANE_DEFAULT_WIDTH, DETAILS_PANE_MAX_WIDTH, DETAILS_PANE_MIN_WIDTH, DiagnosticLogLevel,
    DiagnosticsSettings, HighRiskSettings, INSTALL_DATE_COLUMN_DEFAULT_WIDTH,
    INSTALL_DATE_COLUMN_MAX_WIDTH, INSTALL_DATE_COLUMN_MIN_WIDTH, IntegrationSettings,
    IntelligenceSettings, LeftoverExclusions, NAME_COLUMN_DEFAULT_WIDTH, NAME_COLUMN_MAX_WIDTH,
    NAME_COLUMN_MIN_WIDTH, PUBLISHER_COLUMN_DEFAULT_WIDTH, PUBLISHER_COLUMN_MAX_WIDTH,
    PUBLISHER_COLUMN_MIN_WIDTH, SETTINGS_SCHEMA_VERSION, SIZE_COLUMN_DEFAULT_WIDTH,
    SIZE_COLUMN_MAX_WIDTH, SIZE_COLUMN_MIN_WIDTH, StartupPage, UNINSTALL_TIMEOUT_DEFAULT_SECS,
    UNINSTALL_TIMEOUT_MAX_SECS, UNINSTALL_TIMEOUT_MIN_SECS, UiSettings, UpdateChannel,
    UpdateSettings, VERSION_COLUMN_DEFAULT_WIDTH, VERSION_COLUMN_MAX_WIDTH,
    VERSION_COLUMN_MIN_WIDTH, VisibleColumns, WINDOW_MAX_HEIGHT, WINDOW_MAX_WIDTH,
    WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WindowPlacement,
};
pub use slimming::{SlimmingCandidate, SlimmingPlan, build_slimming_plan};
pub use snapshot::{
    ChangedFilesystemEntry, ChangedRegistryEntry, FilesystemKind, FilesystemSnapshotEntry,
    RegistryKeyRef, RegistrySnapshotEntry, SnapshotDiff, SnapshotTimestamp, UninstallSnapshot,
    diff_snapshots, normalize_registry_path,
};
pub use uninstall::{
    MsiAction, UninstallCommand, is_product_code, parse as parse_uninstall_string,
};
pub use uninstall_plan::{
    ELEVATION_PROTOCOL_VERSION, ElevatedCleanupMode, ElevatedCleanupRequest,
    ElevatedCleanupResponse, ElevationRequest, ElevationResponse, JobTransitionError, PlanError,
    PlannedUninstallCommand, UninstallJob, UninstallMode, UninstallPlan, UninstallResult,
    classify_exit_code,
};
pub use updater::{
    Ed25519Verifier, MinisignPublicKey, MinisignSignature, MldsaVerifier,
    OFFICIAL_MINISIGN_PUBLIC_KEY, PendingUpdateState, SemVer, UPDATE_ACCELERATION_PRESETS,
    UPDATE_MANIFEST_SCHEMA_VERSION, UpdateAsset, UpdateAssetKind, UpdateCheckResult,
    UpdateManifest, UpdateVerifyError, channel_manifest_filename, channel_slug, decode_base64,
    encode_base64, extract_proxy_url, normalize_environment_proxy, normalize_mirror_route,
    normalize_proxy_setting, normalize_update_route, parse_github_latest_release_tag,
    resolve_manifest_urls, validate_https_url, verify_signed_update_manifest,
};
pub use windows_path::{NormalizedPath, WindowsPathError};
