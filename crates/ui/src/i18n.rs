//! Interface strings for the supported locales.

use std::sync::LazyLock;

use serde::Deserialize;
use unis_core::AppLanguage;

static ZH_CN: LazyLock<Strings> = LazyLock::new(|| {
    Strings::parse(include_str!("../../../locales/zh-CN.json")).expect("zh-CN locale is valid")
});
static ZH_TW: LazyLock<Strings> = LazyLock::new(|| {
    Strings::parse(include_str!("../../../locales/zh-TW.json")).expect("zh-TW locale is valid")
});
static EN: LazyLock<Strings> = LazyLock::new(|| {
    Strings::parse(include_str!("../../../locales/en.json")).expect("en locale is valid")
});

/// Locale used by the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    ZhCn,
    ZhTw,
    En,
}

impl Locale {
    /// Every locale shipped with the application.
    pub const ALL: [Locale; 3] = [Locale::ZhCn, Locale::ZhTw, Locale::En];

    /// BCP 47 tag for the locale, also accepted by `UNIS_LANG`.
    pub fn code(self) -> &'static str {
        match self {
            Locale::ZhCn => "zh-CN",
            Locale::ZhTw => "zh-TW",
            Locale::En => "en",
        }
    }

    /// Parse a language tag or a loose prefix such as `en-US`, `zh-Hant`, or `zh-Hans`.
    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase();
        if normalized.starts_with("en") {
            Some(Locale::En)
        } else if normalized.starts_with("zh-tw")
            || normalized.starts_with("zh-hk")
            || normalized.starts_with("zh-mo")
            || normalized.starts_with("zh-hant")
        {
            Some(Locale::ZhTw)
        } else if normalized.starts_with("zh") {
            Some(Locale::ZhCn)
        } else {
            None
        }
    }

    /// Pick the interface locale from `UNIS_LANG`, falling back to zh-CN.
    pub fn preferred() -> Self {
        std::env::var("UNIS_LANG")
            .ok()
            .and_then(|value| Self::parse(&value))
            .unwrap_or(Locale::ZhCn)
    }

    /// Toggle between Chinese and English for quick toolbar switching.
    pub fn toggled(self) -> Self {
        match self {
            Locale::ZhCn | Locale::ZhTw => Locale::En,
            Locale::En => Locale::ZhCn,
        }
    }

    /// Strings for this locale.
    pub fn strings(self) -> &'static Strings {
        match self {
            Locale::ZhCn => &ZH_CN,
            Locale::ZhTw => &ZH_TW,
            Locale::En => &EN,
        }
    }
}

impl From<AppLanguage> for Locale {
    fn from(language: AppLanguage) -> Self {
        match language {
            AppLanguage::ZhCn => Locale::ZhCn,
            AppLanguage::ZhTw => Locale::ZhTw,
            AppLanguage::En => Locale::En,
        }
    }
}

impl From<Locale> for AppLanguage {
    fn from(locale: Locale) -> Self {
        match locale {
            Locale::ZhCn => AppLanguage::ZhCn,
            Locale::ZhTw => AppLanguage::ZhTw,
            Locale::En => AppLanguage::En,
        }
    }
}

/// All user-facing texts of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strings {
    pub search_placeholder: String,
    pub search_label: String,
    pub refresh: String,
    pub refresh_tooltip: String,
    pub scan_uninstalled: String,
    pub scan_uninstalled_tooltip: String,
    pub scan_dialog_title: String,
    pub scan_dialog_body: String,
    pub scan_target_label: String,
    pub scan_target_placeholder: String,
    pub scan_empty_error: String,
    pub scan_start: String,
    pub scan_running_title: String,
    pub scan_failed_title: String,
    pub scan_failed_body: String,
    pub scan_exact_match_hint: String,
    pub scan_exact_title: String,
    pub scan_global_title: String,
    pub scan_global_hint: String,
    pub scan_global_cached_hint: String,
    pub scan_global_action: String,
    pub scan_global_view_cached: String,
    pub scan_global_scope: String,
    pub scan_global_running_title: String,
    pub scan_phase_discovering: String,
    pub scan_phase_registry: String,
    pub scan_phase_files: String,
    pub scan_phase_registry_snapshot: String,
    pub scan_phase_evaluating: String,
    pub scan_cancel: String,
    pub scan_cancelling: String,
    pub scan_progress_body: String,
    pub scan_progress_cancelling_body: String,
    pub scan_progress_locations: String,
    pub scan_progress_registry: String,
    pub scan_progress_snapshot: String,
    pub scan_progress_entries: String,
    pub scan_progress_candidates: String,
    pub scan_progress_location: String,
    pub scan_complete_title: String,
    pub scan_complete_body: String,
    pub scan_cancelled_dialog_notice: String,
    pub scan_cancelled_previous_alert: String,
    pub uninstall_scan_cancelled_title: String,
    pub uninstall_scan_cancelled_body: String,
    pub task_view: String,
    pub task_hide: String,
    pub task_hide_tooltip: String,
    pub task_details_show: String,
    pub task_details_hide: String,
    pub task_cancel_effect_uninstall: String,
    pub task_cancel_effect_cleanup_backup: String,
    pub task_cancel_effect_cleanup_permanent: String,
    pub task_detail_phase: String,
    pub task_detail_mode: String,
    pub task_mode_backup: String,
    pub task_mode_permanent: String,
    pub task_scan_cancelled_title: String,
    pub task_outcome_review: String,
    pub task_outcome_continue_cleanup: String,
    pub task_outcome_dismiss: String,
    pub list_separator: String,
    pub review_resume_title: String,
    pub review_resume_action: String,
    pub review_discard: String,
    pub switch_language: String,
    pub switch_language_short: String,
    pub toggle_theme: String,
    pub settings: String,
    pub page_software: String,
    pub page_store_apps: String,
    pub page_system_components: String,
    pub page_updates: String,
    pub settings_intro: String,
    pub settings_language: String,
    pub settings_language_hint: String,
    pub language_zh_cn: String,
    pub language_en: String,
    pub settings_theme: String,
    pub settings_theme_hint: String,
    pub theme_system: String,
    pub theme_light: String,
    pub theme_dark: String,
    pub settings_appearance: String,
    pub settings_appearance_hint: String,
    pub settings_group_theme_colors: String,
    pub settings_group_theme_colors_hint: String,
    pub settings_group_window: String,
    pub settings_group_window_hint: String,
    pub settings_group_motion: String,
    pub settings_group_motion_hint: String,
    pub settings_base_palette: String,
    pub settings_base_palette_hint: String,
    pub base_palette_neutral: String,
    pub base_palette_cool: String,
    pub base_palette_warm: String,
    pub base_palette_sage: String,
    pub base_palette_custom: String,
    pub settings_accent: String,
    pub settings_accent_hint: String,
    pub accent_system: String,
    pub accent_blue: String,
    pub accent_teal: String,
    pub accent_violet: String,
    pub accent_amber: String,
    pub accent_rose: String,
    pub accent_custom: String,
    pub accent_derived: String,
    pub accent_applied: String,
    pub settings_material: String,
    pub settings_material_hint: String,
    pub material_system: String,
    pub material_solid: String,
    pub material_mica: String,
    pub material_current_mica: String,
    pub material_current_solid: String,
    pub material_reason_unsupported_version: String,
    pub material_reason_composition: String,
    pub material_reason_renderer: String,
    pub material_reason_transparency: String,
    pub material_reason_high_contrast: String,
    pub settings_motion: String,
    pub settings_motion_hint: String,
    pub motion_system: String,
    pub motion_full: String,
    pub motion_reduced: String,
    pub motion_off: String,
    pub motion_full_hint: String,
    pub motion_reduced_hint: String,
    pub motion_off_hint: String,
    pub appearance_current: String,
    pub settings_high_contrast: String,
    pub settings_high_contrast_hint: String,
    pub settings_reset_appearance: String,
    pub settings_reset_appearance_hint: String,
    pub settings_columns: String,
    pub settings_columns_hint: String,
    pub settings_reset_columns: String,
    pub settings_reset: String,
    pub settings_load_error: String,
    pub settings_save_error: String,
    pub settings_reset_error: String,
    pub col_name: String,
    pub col_publisher: String,
    pub col_version: String,
    pub col_size: String,
    pub col_install_date: String,
    pub loading_title: String,
    pub loading_body: String,
    pub loading_short: String,
    pub error_title: String,
    pub error_body: String,
    pub error_detail: String,
    pub retry: String,
    pub empty_title: String,
    pub empty_body: String,
    pub empty_category_title: String,
    pub empty_category_body: String,
    pub no_results_title: String,
    pub no_results_body: String,
    pub clear_filters: String,
    pub status_counts: String,
    pub status_loading: String,
    pub status_error: String,
    pub details_title: String,
    pub details_empty_title: String,
    pub details_empty_body: String,
    pub detail_version: String,
    pub detail_size: String,
    pub detail_install_date: String,
    pub detail_scope: String,
    pub detail_source: String,
    pub detail_install_location: String,
    pub detail_uninstall_command: String,
    pub detail_quiet_uninstall_command: String,
    pub copy_value: String,
    pub copy_field: String,
    pub scope_machine: String,
    pub scope_current_user: String,
    pub source_msi: String,
    pub source_registry: String,
    pub badge_system_component: String,
    pub badge_update: String,
    pub unknown: String,
    pub msi_managed_uninstall: String,
    pub table_missing: String,
    pub uninstall_action: String,
    pub uninstall_action_tooltip: String,
    pub uninstall_dialog_title: String,
    pub uninstall_dialog_intro: String,
    pub uninstall_guide_vendor_title: String,
    pub uninstall_guide_vendor_body: String,
    pub uninstall_guide_unis_title: String,
    pub uninstall_guide_unis_body: String,
    pub uninstall_mode_interactive: String,
    pub uninstall_mode_silent: String,
    pub uninstall_mode_interactive_hint: String,
    pub uninstall_mode_silent_hint: String,
    pub uninstall_silent_unavailable: String,
    pub uninstall_plan_label: String,
    pub uninstall_plan_error: String,
    pub uninstall_elevation_required: String,
    pub uninstall_elevation_not_required: String,
    pub uninstall_cancel: String,
    pub uninstall_confirm: String,
    pub uninstall_running_title: String,
    pub uninstall_running_body: String,
    pub uninstall_stage_capturing_snapshot: String,
    pub uninstall_stage_preparing: String,
    pub uninstall_stage_elevating: String,
    pub uninstall_stage_running: String,
    pub uninstall_stage_waiting_exit: String,
    pub uninstall_progress_pid: String,
    pub uninstall_cancel_wait: String,
    pub uninstall_cancelling: String,
    pub uninstall_scanning_title: String,
    pub uninstall_scanning_body: String,
    pub uninstall_scan_failed_title: String,
    pub uninstall_scan_failed_body: String,
    pub uninstall_result_title_success: String,
    pub uninstall_result_body_success: String,
    pub uninstall_result_title_cancelled: String,
    pub uninstall_result_body_cancelled: String,
    pub uninstall_result_title_wait_cancelled: String,
    pub uninstall_result_body_wait_cancelled: String,
    pub uninstall_result_title_reboot: String,
    pub uninstall_result_body_reboot: String,
    pub uninstall_result_body_reboot_short: String,
    pub uninstall_result_title_timeout: String,
    pub uninstall_result_body_timeout: String,
    pub uninstall_result_title_failed: String,
    pub uninstall_result_body_failed: String,
    pub uninstall_result_body_failed_unknown: String,
    pub uninstall_result_title_error: String,
    pub receipt_title: String,
    pub receipt_verification: String,
    pub receipt_state_confirmed_removed: String,
    pub receipt_state_reboot_pending: String,
    pub receipt_state_still_present: String,
    pub receipt_state_unknown: String,
    pub receipt_registration_removed: String,
    pub receipt_registration_present: String,
    pub receipt_registration_unknown: String,
    pub receipt_installation_removed: String,
    pub receipt_installation_present: String,
    pub receipt_installation_unknown: String,
    pub receipt_quarantined: String,
    pub receipt_no_cleanup: String,
    pub receipt_permanent_deleted: String,
    pub receipt_vendor_irreversible: String,
    pub close: String,
    pub leftover_cleanup_action: String,
    pub leftover_cleanup_done: String,
    pub leftover_cleaning: String,
    pub leftover_cleanup_error: String,
    pub leftover_cleanup_failed_title: String,
    pub leftover_cleanup_done_title: String,
    pub leftover_cleanup_done_body: String,
    pub leftover_cleanup_done_body_skipped: String,
    pub leftover_cleanup_nothing_title: String,
    pub leftover_cleanup_nothing_body: String,
    pub leftover_rescan_title: String,
    pub leftover_rescan_body: String,
    pub leftover_rescan_failed_title: String,
    pub leftover_rescan_failed_body: String,
    pub leftover_rescan_failed_alert: String,
    pub leftover_refresh_action: String,
    pub leftover_refresh_tooltip: String,
    pub leftover_refreshing_title: String,
    pub leftover_refreshing_body: String,
    pub leftover_refresh_failed_alert: String,
    pub leftover_refresh_done_title: String,
    pub leftover_refresh_done_body: String,
    pub leftover_cleanup_confirm_title: String,
    pub leftover_cleanup_confirm_body: String,
    pub leftover_cleanup_confirm_breakdown: String,
    pub leftover_cleanup_confirm_backup_hint: String,
    pub leftover_cleanup_confirm_action: String,
    pub leftover_cleanup_backup_option: String,
    pub leftover_cleanup_permanent_body: String,
    pub leftover_cleanup_permanent_warning: String,
    pub leftover_cleanup_permanent_action: String,
    pub leftover_cleanup_back: String,
    pub leftover_cleanup_more: String,
    pub leftover_cleaning_title: String,
    pub leftover_cleaning_body: String,
    pub leftover_cleaning_permanent_title: String,
    pub leftover_cleaning_permanent_body: String,
    pub leftover_cleaning_stage_occupancy: String,
    pub leftover_cleaning_stage_capturing: String,
    pub leftover_cleaning_stage_finalizing: String,
    pub leftover_cleaning_stage_deleting: String,
    pub leftover_cleaning_progress_count: String,
    pub leftover_cleaning_progress_deleted: String,
    pub leftover_cancel_cleaning: String,
    pub leftover_cleaning_cancelling: String,
    pub leftover_cleaning_cancelling_permanent: String,
    pub leftover_cleanup_cancelled_title: String,
    pub leftover_cleanup_cancelled_nothing_moved: String,
    pub leftover_cleanup_cancelled_rolled_back: String,
    pub leftover_cleanup_cancelled_incomplete: String,
    pub leftover_cleanup_cancelled_permanent_nothing: String,
    pub leftover_cleanup_cancelled_permanent_partial: String,
    pub leftover_permanent_cleanup_done_title: String,
    pub leftover_permanent_cleanup_done_body: String,
    pub leftover_permanent_cleanup_done_body_skipped: String,
    pub backups: String,
    pub backups_button_count: String,
    pub backups_tooltip: String,
    pub backups_title: String,
    pub backups_summary: String,
    pub backups_loading: String,
    pub backups_empty_title: String,
    pub backups_empty_body: String,
    pub backups_error: String,
    pub backups_retry: String,
    pub backups_refresh: String,
    pub backups_action_error: String,
    pub backup_unknown_app: String,
    pub backup_summary_line: String,
    pub backup_id_line: String,
    pub backup_restore: String,
    pub backup_restore_tooltip: String,
    pub backup_delete: String,
    pub backup_delete_tooltip: String,
    pub backup_preparing_title: String,
    pub backup_preparing_body: String,
    pub restore_confirm_title: String,
    pub restore_confirm_body: String,
    pub restore_conflict_warning: String,
    pub restore_conflict_none: String,
    pub restore_conflict_badge: String,
    pub restore_overwrite: String,
    pub restore_confirm_action: String,
    pub restore_overwrite_action: String,
    pub back_to_backups: String,
    pub restore_running_title: String,
    pub restore_running_body: String,
    pub restore_success_title: String,
    pub restore_success_body: String,
    pub delete_backup_confirm_title: String,
    pub delete_backup_confirm_body: String,
    pub delete_backup_confirm_action: String,
    pub delete_running_title: String,
    pub delete_running_body: String,
    pub delete_success_title: String,
    pub delete_success_body: String,
    pub view_backups: String,
    pub status_backups_empty: String,
    pub status_backups_summary: String,
    pub status_backups_loading: String,
    pub status_backups_error: String,
    pub leftover_heading: String,
    pub leftover_heading_global: String,
    pub leftover_global_notice: String,
    pub leftover_after_uninstall_notice: String,
    pub leftover_summary: String,
    pub leftover_snapshot_compared: String,
    pub leftover_selected_summary: String,
    pub leftover_reset_selection: String,
    pub leftover_reset_selection_tooltip: String,
    pub leftover_clear_selection: String,
    pub leftover_section_recommended: String,
    pub leftover_section_recommended_hint: String,
    pub leftover_section_needs_decision: String,
    pub leftover_section_needs_decision_hint: String,
    pub leftover_section_untouched: String,
    pub leftover_section_untouched_hint: String,
    pub leftover_unidentified_app: String,
    pub leftover_app_meta: String,
    pub leftover_evidence_summary: String,
    pub leftover_impact_summary: String,
    pub leftover_item_evidence: String,
    pub leftover_evidence_unknown: String,
    pub leftover_evidence_name_match: String,
    pub leftover_evidence_registered_install_location: String,
    pub leftover_evidence_registered_uninstall_entry: String,
    pub leftover_evidence_verified_association: String,
    pub leftover_evidence_user_confirmed: String,
    pub leftover_impact_install_files: String,
    pub leftover_impact_application_data: String,
    pub leftover_impact_shortcut: String,
    pub leftover_impact_uninstall_registration: String,
    pub leftover_impact_software_settings: String,
    pub leftover_impact_file_association: String,
    pub leftover_impact_com_registration: String,
    pub leftover_impact_service: String,
    pub leftover_impact_startup_entry: String,
    pub leftover_impact_scheduled_task: String,
    pub leftover_impact_protected: String,
    pub leftover_checkbox_label: String,
    pub leftover_empty_title: String,
    pub leftover_empty_body: String,
    pub leftover_source_install_location: String,
    pub leftover_source_application_data: String,
    pub leftover_source_shortcut: String,
    pub leftover_source_uninstall_registry_key: String,
    pub leftover_source_software_registry_key: String,
    pub leftover_source_file_association: String,
    pub leftover_source_com_registry_key: String,
    pub leftover_source_service: String,
    pub leftover_source_startup_entry: String,
    pub leftover_source_scheduled_task: String,
    pub leftover_reason_registered_install_location: String,
    pub leftover_reason_owned_application_data: String,
    pub leftover_reason_verified_shortcut: String,
    pub leftover_reason_registered_uninstall_key: String,
    pub leftover_reason_owned_software_key: String,
    pub leftover_reason_verified_file_association: String,
    pub leftover_reason_verified_com_registration: String,
    pub leftover_reason_owned_service: String,
    pub leftover_reason_owned_startup_entry: String,
    pub leftover_reason_owned_scheduled_task: String,
    pub leftover_reason_user_confirmed: String,
    pub leftover_reason_name_match_requires_review: String,
    pub leftover_reason_ownership_unknown: String,
    pub leftover_reason_path_not_observed: String,
    pub leftover_reason_outside_allowed_roots: String,
    pub leftover_reason_source_target_mismatch: String,
    pub leftover_reason_not_a_shortcut: String,
    pub leftover_reason_protected_root: String,
    pub leftover_reason_protected_system_directory: String,
    pub leftover_reason_protected_user_directory: String,
    pub leftover_reason_protected_application_data: String,
    pub leftover_reason_reparse_point: String,
    pub leftover_reason_nested_reparse_point: String,
    pub leftover_reason_invalid_path: String,
    pub leftover_reason_invalid_registry_path: String,
    pub leftover_reason_protected_registry_root: String,
    pub leftover_reason_registry_scope_not_allowed: String,
    pub leftover_reason_invalid_startup_value_name: String,
    pub page_history: String,
    pub history_title: String,
    pub history_intro: String,
    pub history_loading: String,
    pub history_error: String,
    pub history_retry: String,
    pub history_refresh: String,
    pub history_empty_title: String,
    pub history_empty_body: String,
    pub history_save_error: String,
    pub history_reboot_pending: String,
    pub history_rechecked_at: String,
    pub history_kind_uninstall: String,
    pub history_kind_cleanup: String,
    pub history_kind_restore: String,
    pub history_status_removed: String,
    pub history_status_reboot_pending: String,
    pub history_status_still_present: String,
    pub history_status_unknown: String,
    pub history_status_failed: String,
    pub history_status_cancelled: String,
    pub history_status_timed_out: String,
    pub history_status_completed: String,
    pub history_status_quarantined: String,
    pub history_status_permanent: String,
    pub history_uninstall_removed_detail: String,
    pub history_uninstall_reboot_detail: String,
    pub history_uninstall_still_detail: String,
    pub history_uninstall_unknown_detail: String,
    pub history_uninstall_cancelled_detail: String,
    pub history_uninstall_failed_detail: String,
    pub history_uninstall_timed_out_detail: String,
    pub history_uninstall_error_detail: String,
    pub history_exit_code: String,
    pub history_cleanup_backup_detail: String,
    pub history_cleanup_backup_skipped_detail: String,
    pub history_cleanup_permanent_detail: String,
    pub history_cleanup_permanent_skipped_detail: String,
    pub history_cleanup_cancelled_rolled_back: String,
    pub history_cleanup_cancelled_incomplete: String,
    pub history_restore_detail: String,
    pub history_restore_selected_detail: String,
    pub history_restore_action: String,
    pub history_restore_tooltip: String,
    pub restore_select_hint: String,
    pub owner_action: String,
    pub owner_action_tooltip: String,
    pub owner_dialog_title: String,
    pub owner_dialog_body: String,
    pub owner_path_label: String,
    pub owner_path_placeholder: String,
    pub owner_empty_error: String,
    pub owner_path_action: String,
    pub owner_busy: String,
    pub owner_pick_window_action: String,
    pub owner_pick_window_hint: String,
    pub owner_pick_window_tooltip: String,
    pub owner_picker_hud_hint: String,
    pub owner_picker_hud_untitled: String,
    pub owner_picker_hud_move: String,
    pub owner_drop_zone_title: String,
    pub owner_drop_zone_hint: String,
    pub owner_drop_overlay_title: String,
    pub owner_drop_overlay_body: String,
    pub owner_drop_busy_notice: String,
    pub owner_drop_multi_notice: String,
    pub owner_windows_title: String,
    pub owner_windows_hint: String,
    pub owner_windows_loading: String,
    pub owner_windows_error: String,
    pub owner_windows_empty: String,
    pub owner_window_item: String,
    pub owner_window_untitled: String,
    pub owner_window_filter_placeholder: String,
    pub owner_window_refresh: String,
    pub owner_result_title: String,
    pub owner_result_path: String,
    pub owner_result_shortcut: String,
    pub owner_result_shortcut_target: String,
    pub owner_result_shortcut_missing: String,
    pub owner_result_shortcut_unresolved: String,
    pub owner_result_shortcut_args: String,
    pub owner_result_shortcut_workdir: String,
    pub owner_result_window: String,
    pub owner_result_process: String,
    pub owner_result_executable: String,
    pub owner_result_class: String,
    pub owner_result_product: String,
    pub owner_result_parent: String,
    pub owner_result_access_limited: String,
    pub owner_result_system_host_title: String,
    pub owner_result_system_host: String,
    pub owner_reveal_action: String,
    pub owner_reveal_tooltip: String,
    pub owner_reveal_failed: String,
    pub owner_scan_associations_action: String,
    pub owner_scan_associations_tooltip: String,
    pub owner_scan_associations_heading: String,
    pub owner_scan_associations_body: String,
    pub owner_scan_associations_running: String,
    pub owner_pick_again: String,
    pub owner_matches_heading: String,
    pub owner_match_evidence: String,
    pub owner_no_matches: String,
    pub owner_no_matches_body: String,
    pub owner_uninstall_action: String,
    pub owner_uninstall_tooltip: String,
    pub owner_orphan_heading: String,
    pub owner_orphan_body: String,
    pub owner_orphan_body_uncertain: String,
    pub owner_orphan_action: String,
    pub owner_orphan_tooltip: String,
    pub owner_back: String,
    pub source_appx: String,
    pub appx_settings_managed: String,
    pub appx_manage_action: String,
    pub appx_manage_tooltip: String,
    pub appx_manage_failed_title: String,
    pub appx_manage_failed_body: String,
    pub settings_search_placeholder: String,
    pub settings_cat_all: String,
    pub settings_cat_general: String,
    pub settings_cat_general_hint: String,
    pub settings_cat_appearance: String,
    pub settings_cat_appearance_hint: String,
    pub settings_cat_uninstall: String,
    pub settings_cat_uninstall_hint: String,
    pub settings_cat_safety: String,
    pub settings_cat_safety_hint: String,
    pub settings_cat_updates: String,
    pub settings_cat_updates_hint: String,
    pub settings_cat_about: String,
    pub settings_cat_about_hint: String,
    pub settings_group_general_startup: String,
    pub settings_group_general_layout: String,
    pub settings_group_general_shortcuts: String,
    pub settings_startup_page: String,
    pub settings_startup_page_hint: String,
    pub settings_remember_window: String,
    pub settings_remember_window_hint: String,
    pub settings_reset_window: String,
    pub settings_single_instance: String,
    pub settings_single_instance_hint: String,
    pub settings_details_visible: String,
    pub settings_details_visible_hint: String,
    pub settings_details_width: String,
    pub settings_details_width_hint: String,
    pub settings_details_compact: String,
    pub settings_details_standard: String,
    pub settings_details_wide: String,
    pub settings_visible_columns: String,
    pub settings_visible_columns_hint: String,
    pub settings_group_uninstall_flow: String,
    pub settings_confirm_delete: String,
    pub settings_confirm_delete_hint: String,
    pub settings_auto_scan: String,
    pub settings_auto_scan_hint: String,
    pub settings_timeout: String,
    pub settings_timeout_hint: String,
    pub settings_timeout_minutes: String,
    pub settings_group_backup_defaults: String,
    pub settings_default_backup: String,
    pub settings_default_backup_hint: String,
    pub settings_backup_retention: String,
    pub settings_backup_retention_hint: String,
    pub settings_backup_retention_days: String,
    pub settings_backup_warn_mb: String,
    pub settings_backup_warn_mb_hint: String,
    pub settings_option_off: String,
    pub settings_group_intelligence: String,
    pub settings_bg_sizing: String,
    pub settings_bg_sizing_hint: String,
    pub settings_silent_hints: String,
    pub settings_silent_hints_hint: String,
    pub settings_semantic_hints: String,
    pub settings_semantic_hints_hint: String,
    pub settings_reappearance_alerts: String,
    pub settings_reappearance_alerts_hint: String,
    pub settings_cohort_hints: String,
    pub settings_cohort_hints_hint: String,
    pub settings_group_exclusions: String,
    pub settings_exclusions_title: String,
    pub settings_exclusions_hint: String,
    pub settings_exclusions_empty: String,
    pub settings_exclusions_count: String,
    pub settings_exclusions_clear: String,
    pub settings_custom_rules: String,
    pub settings_custom_rules_hint: String,
    pub settings_custom_rules_default: String,
    pub settings_safety_floor_title: String,
    pub settings_safety_floor_body: String,
    pub settings_group_high_risk: String,
    pub settings_hr_system_components: String,
    pub settings_hr_system_components_hint: String,
    pub settings_hr_non_allowlisted: String,
    pub settings_hr_non_allowlisted_hint: String,
    pub settings_hr_process_term: String,
    pub settings_hr_process_term_hint: String,
    pub settings_hr_appx_removal: String,
    pub settings_hr_appx_removal_hint: String,
    pub settings_group_integration: String,
    pub settings_cli_path: String,
    pub settings_cli_path_hint: String,
    pub settings_explorer_menu: String,
    pub settings_explorer_menu_hint: String,
    pub settings_group_portable: String,
    pub settings_portable_roots: String,
    pub settings_portable_roots_hint: String,
    pub settings_portable_empty: String,
    pub settings_group_updates: String,
    pub settings_update_auto: String,
    pub settings_update_auto_hint: String,
    pub settings_update_channel: String,
    pub settings_update_channel_hint: String,
    pub settings_channel_stable: String,
    pub settings_channel_rc: String,
    pub settings_channel_nightly: String,
    pub settings_group_diagnostics: String,
    pub settings_log_level: String,
    pub settings_log_level_hint: String,
    pub settings_log_error: String,
    pub settings_log_warn: String,
    pub settings_log_info: String,
    pub settings_log_debug: String,
    pub settings_redact_reports: String,
    pub settings_redact_reports_hint: String,
    pub settings_force_warp: String,
    pub settings_force_warp_hint: String,
    pub settings_about_tagline: String,
    pub settings_about_version: String,
    pub settings_about_channel: String,
    pub settings_about_license: String,
    pub settings_about_official: String,
    pub settings_about_trust_note: String,
    pub settings_about_whats_new: String,
    pub settings_about_licenses: String,
    pub settings_about_remove_group: String,
    pub settings_about_remove_title: String,
    pub settings_about_remove_hint: String,
    pub settings_about_remove_action: String,
    pub self_uninstall_confirm_title: String,
    pub self_uninstall_confirm_installed: String,
    pub self_uninstall_confirm_portable: String,
    pub self_uninstall_confirm_action: String,
    pub self_uninstall_done_title: String,
    pub self_uninstall_done_installed: String,
    pub self_uninstall_done_portable: String,
    pub self_uninstall_failed_title: String,
    pub self_uninstall_failed_body: String,
    pub shortcuts_search: String,
    pub shortcuts_locator: String,
    pub shortcuts_uninstall: String,
    pub shortcuts_switch_tabs: String,
    pub shortcuts_cycle_tabs: String,
    pub shortcuts_close: String,
    pub settings_no_matches: String,
    pub filter_all: String,
    pub filter_large: String,
    pub filter_recent: String,
    pub filter_msi: String,
    pub filter_exe: String,
    pub filter_current_user: String,
    pub filter_all_users: String,
    pub export_csv: String,
    pub export_json: String,
    pub export_done_title: String,
    pub export_done_body: String,
    pub export_failed_title: String,
    pub export_failed_body: String,
    pub toggle_details_pane: String,
    pub shortcuts_title: String,
    pub shortcuts_tooltip: String,
    pub shortcuts_help: String,
    pub details_open_folder: String,
    pub details_open_regedit: String,
    pub ctx_uninstall: String,
    pub ctx_uninstall_silent: String,
    pub ctx_scan_leftovers: String,
    pub ctx_open_folder: String,
    pub ctx_open_regedit: String,
    pub ctx_copy_name: String,
    pub ctx_copy_location: String,
    pub ctx_copy_uninstall_cmd: String,
    pub ctx_exclude_app: String,
    pub ctx_excluded_notice_title: String,
    pub ctx_excluded_notice_body: String,
    pub regedit_failed_title: String,
    pub regedit_failed_body: String,
    pub integration_failed_title: String,
    pub integration_failed_body: String,
    pub task_cancel_effect_not_cancellable: String,
    pub backups_retention_notice_title: String,
    pub backups_retention_notice_old: String,
    pub backups_retention_notice_size: String,
    pub semantic_user_data: String,
    pub semantic_config: String,
    pub semantic_cache: String,
    pub semantic_logs: String,
    pub sig_valid: String,
    pub sig_untrusted: String,
    pub sig_unsigned: String,
    pub details_modify_action: String,
    pub details_force_remove: String,
    pub details_broken_banner: String,
    pub details_footprint_title: String,
    pub details_footprint_program: String,
    pub details_footprint_userdata: String,
    pub details_footprint_cache: String,
    pub details_cohort_title: String,
    pub details_cohort_queue: String,
    pub details_silent_hint: String,
    pub reappearance_banner_title: String,
    pub reappearance_banner_body: String,
    pub reappearance_dismiss: String,
    pub batch_queue_summary: String,
    pub batch_queue_start: String,
    pub batch_queue_clear: String,
    pub batch_queue_done_title: String,
    pub batch_queue_done_body: String,
    pub ctx_add_batch: String,
    pub appx_remove_action: String,
    pub appx_remove_confirm_title: String,
    pub appx_remove_confirm_body: String,
    pub appx_remove_system_warning: String,
    pub appx_remove_running_title: String,
    pub appx_remove_done_title: String,
    pub appx_remove_done_body: String,
    pub appx_remove_failed_title: String,
    pub force_remove_title: String,
    pub force_remove_body: String,
    pub force_remove_system_locked: String,
    pub force_remove_scan_action: String,
    pub permission_denied_title: String,
    pub permission_denied_body: String,
    pub permission_denied_open_settings: String,
    pub settings_diag_report_title: String,
    pub settings_diag_report_hint: String,
    pub settings_diag_generate: String,
    pub settings_diag_copy: String,
    pub settings_diag_save: String,
    pub settings_diag_saved_title: String,
    pub settings_diag_saved_body: String,
    pub settings_diag_save_failed_title: String,
    pub settings_diag_save_failed_body: String,
    pub settings_diag_issue_hint: String,
    pub language_zh_tw: String,
    pub settings_update_check_title: String,
    pub settings_update_check_hint: String,
    pub settings_update_check_action: String,
    pub settings_update_checking: String,
    pub settings_update_uptodate: String,
    pub settings_update_available: String,
    pub settings_update_failed: String,
    pub settings_update_mirror_title: String,
    pub settings_update_mirror_hint: String,
    pub settings_update_mirror_none: String,
}

impl Strings {
    /// Parse a locale catalog.
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Replace `{name}` placeholders with their provided values.
    pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
        let mut text = template.to_string();
        for (name, value) in values {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    /// Count-aware pluralization helper (replaces `item(s)` / `backup(s)` style templates).
    pub fn plural<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
        if count == 1 { singular } else { plural }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn catalog_map(json: &str) -> BTreeMap<String, String> {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        value
            .as_object()
            .expect("catalog is an object")
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().expect("string entry").to_string()))
            .collect()
    }

    fn extract_placeholders(text: &str) -> BTreeSet<String> {
        let mut placeholders = BTreeSet::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{'
                && let Some(end) = text[i + 1..].find('}')
            {
                let inner = &text[i + 1..i + 1 + end];
                if !inner.is_empty()
                    && inner
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    placeholders.insert(inner.to_string());
                }
                i = i + 2 + end;
                continue;
            }
            i += 1;
        }
        placeholders
    }

    #[test]
    fn locales_have_the_same_non_empty_keys_and_matching_placeholders() {
        let zh_cn = catalog_map(include_str!("../../../locales/zh-CN.json"));
        let zh_tw = catalog_map(include_str!("../../../locales/zh-TW.json"));
        let en = catalog_map(include_str!("../../../locales/en.json"));

        let en_keys: BTreeSet<&String> = en.keys().collect();
        let zh_cn_keys: BTreeSet<&String> = zh_cn.keys().collect();
        let zh_tw_keys: BTreeSet<&String> = zh_tw.keys().collect();
        assert_eq!(en_keys, zh_cn_keys, "en vs zh-CN key mismatch");
        assert_eq!(en_keys, zh_tw_keys, "en vs zh-TW key mismatch");

        for (locale, map) in [
            (Locale::ZhCn, &zh_cn),
            (Locale::ZhTw, &zh_tw),
            (Locale::En, &en),
        ] {
            for (key, text) in map {
                assert!(
                    !text.trim().is_empty(),
                    "{key} is empty for {}",
                    locale.code()
                );
                assert_eq!(
                    extract_placeholders(text),
                    extract_placeholders(&en[key]),
                    "placeholder mismatch for key '{key}' in {}",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn templates_and_plural_helper_work() {
        let filled = Strings::fill(
            "{shown} / {total} items",
            &[("shown", "3"), ("total", "12")],
        );
        assert_eq!(filled, "3 / 12 items");
        assert_eq!(Strings::plural(1, "1 backup", "2 backups"), "1 backup");
        assert_eq!(Strings::plural(0, "1 backup", "0 backups"), "0 backups");
        assert_eq!(Strings::plural(3, "1 backup", "3 backups"), "3 backups");
    }

    #[test]
    fn parses_language_tags() {
        assert_eq!(Locale::parse("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh-Hans"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("zh-Hant"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("en-US"), Some(Locale::En));
        assert_eq!(Locale::parse("fr"), None);
        assert_eq!(Locale::ZhCn.toggled(), Locale::En);
        assert_eq!(Locale::ZhTw.toggled(), Locale::En);
        assert_eq!(Locale::En.toggled(), Locale::ZhCn);
        assert_eq!(Locale::from(AppLanguage::En), Locale::En);
        assert_eq!(Locale::from(AppLanguage::ZhTw), Locale::ZhTw);
        assert_eq!(AppLanguage::from(Locale::ZhCn), AppLanguage::ZhCn);
        assert_eq!(AppLanguage::from(Locale::ZhTw), AppLanguage::ZhTw);
    }
}
