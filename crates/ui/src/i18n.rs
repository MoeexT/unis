//! Interface strings for the supported locales.

use std::sync::LazyLock;

use serde::Deserialize;

static ZH_CN: LazyLock<Strings> = LazyLock::new(|| {
    Strings::parse(include_str!("../../../locales/zh-CN.json")).expect("zh-CN locale is valid")
});
static EN: LazyLock<Strings> = LazyLock::new(|| {
    Strings::parse(include_str!("../../../locales/en.json")).expect("en locale is valid")
});

/// Locale used by the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    ZhCn,
    En,
}

impl Locale {
    /// Every locale shipped with the application.
    pub const ALL: [Locale; 2] = [Locale::ZhCn, Locale::En];

    /// BCP 47 tag for the locale, also accepted by `UNIS_LANG`.
    pub fn code(self) -> &'static str {
        match self {
            Locale::ZhCn => "zh-CN",
            Locale::En => "en",
        }
    }

    /// Parse a language tag or a loose prefix such as `en-US` or `zh-Hans`.
    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase();
        if normalized.starts_with("en") {
            Some(Locale::En)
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

    /// The other supported locale.
    pub fn toggled(self) -> Self {
        match self {
            Locale::ZhCn => Locale::En,
            Locale::En => Locale::ZhCn,
        }
    }

    /// Strings for this locale.
    pub fn strings(self) -> &'static Strings {
        match self {
            Locale::ZhCn => &ZH_CN,
            Locale::En => &EN,
        }
    }
}

/// All user-facing texts of the interface.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strings {
    pub search_placeholder: String,
    pub search_label: String,
    pub show_system_and_updates: String,
    pub refresh: String,
    pub refresh_tooltip: String,
    pub switch_language: String,
    pub switch_language_short: String,
    pub toggle_theme: String,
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
    pub no_results_title: String,
    pub no_results_body: String,
    pub clear_filters: String,
    pub status_counts: String,
    pub status_hidden: String,
    pub status_all_shown: String,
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
    pub scope_machine: String,
    pub scope_current_user: String,
    pub source_msi: String,
    pub source_registry: String,
    pub badge_system_component: String,
    pub badge_update: String,
    pub unknown: String,
    pub msi_managed_uninstall: String,
    pub table_missing: String,
    pub leftover_heading: String,
    pub leftover_summary: String,
    pub leftover_selected_summary: String,
    pub leftover_reset_selection: String,
    pub leftover_reset_selection_tooltip: String,
    pub leftover_clear_selection: String,
    pub leftover_group_safe: String,
    pub leftover_group_safe_hint: String,
    pub leftover_group_review: String,
    pub leftover_group_review_hint: String,
    pub leftover_group_protected: String,
    pub leftover_group_protected_hint: String,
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
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn keys(json: &str) -> BTreeSet<String> {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        value
            .as_object()
            .expect("catalog is an object")
            .keys()
            .cloned()
            .collect()
    }

    #[test]
    fn locales_have_the_same_non_empty_keys() {
        let zh = include_str!("../../../locales/zh-CN.json");
        let en = include_str!("../../../locales/en.json");
        assert_eq!(keys(zh), keys(en));
        for (locale, raw) in [(Locale::ZhCn, zh), (Locale::En, en)] {
            let value: serde_json::Value = serde_json::from_str(raw).expect("valid JSON");
            for (key, entry) in value.as_object().expect("catalog is an object") {
                let text = entry.as_str().expect("catalog entries are strings");
                assert!(
                    !text.trim().is_empty(),
                    "{key} is empty for {}",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn templates_replace_every_placeholder() {
        let filled = Strings::fill(
            "{shown} / {total} items",
            &[("shown", "3"), ("total", "12")],
        );
        assert_eq!(filled, "3 / 12 items");
    }

    #[test]
    fn parses_language_tags() {
        assert_eq!(Locale::parse("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh-Hans"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("en-US"), Some(Locale::En));
        assert_eq!(Locale::parse("fr"), None);
        assert_eq!(Locale::ZhCn.toggled(), Locale::En);
        assert_eq!(Locale::En.toggled(), Locale::ZhCn);
    }
}
