//! Filtering and ordering rules for the installed-application list.
//!
//! Keeping these rules free of GPUI makes them reusable by the GUI, the CLI
//! and future exports, and lets the UI delegate sorting on a stable snapshot.

use std::cmp::Ordering;

use crate::{
    AppSortKey, InstallScope, InstalledApp, RegistryHive, RegistryView, SortDirection, SortSpec,
};

/// Parse a registry application identifier (`registry:<hive>:<view>:<key>`).
pub fn parse_registry_app_id(target: &str) -> Option<(RegistryHive, RegistryView, String)> {
    let mut parts = target.trim().splitn(4, ':');
    if !parts.next()?.eq_ignore_ascii_case("registry") {
        return None;
    }
    let hive = match parts.next()?.to_ascii_lowercase().as_str() {
        "hkcu" => RegistryHive::CurrentUser,
        "hklm" => RegistryHive::LocalMachine,
        _ => return None,
    };
    let view = match parts.next()? {
        "64" => RegistryView::Registry64,
        "32" => RegistryView::Registry32,
        _ => return None,
    };
    let key = parts.next()?;
    if key.is_empty() || matches!(key, "." | "..") || key.contains(['\\', '/', '\0']) {
        return None;
    }
    Some((hive, view, key.to_string()))
}

/// The installed-app category shown by one top-level page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppCategory {
    /// Desktop applications that are not Store/MSIX packages, system
    /// components, or updates.
    #[default]
    Software,
    /// Current-user Store and MSIX packages.
    StoreApps,
    /// Windows and vendor components marked as system-managed.
    SystemComponents,
    /// Updates and servicing entries.
    Updates,
    /// Every installed entry, used by whole-inventory readers.
    All,
}

impl AppCategory {
    /// Whether an application belongs to this category.
    pub fn contains(self, app: &InstalledApp) -> bool {
        match self {
            Self::Software => {
                !app.system_component
                    && !app.is_update
                    && !matches!(app.source, crate::AppSource::Appx { .. })
            }
            Self::StoreApps => {
                !app.system_component
                    && !app.is_update
                    && matches!(app.source, crate::AppSource::Appx { .. })
            }
            Self::SystemComponents => app.system_component,
            Self::Updates => !app.system_component && app.is_update,
            Self::All => true,
        }
    }
}

/// Quick filter pill narrowing the current installed-app view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickFilter {
    #[default]
    All,
    /// Estimated size >= 100 MiB (102,400 KiB).
    Large,
    /// Installed on or after `AppFilter::recent_cutoff_yyyymmdd`.
    Recent,
    /// Windows Installer (MSI) entries.
    MsiOnly,
    /// Non-MSI desktop registry entries.
    ExeOnly,
    /// Current-user installations.
    CurrentUser,
    /// Machine-wide installations.
    AllUsers,
}

/// Minimum size (100 MiB in KiB) for [`QuickFilter::Large`].
pub const LARGE_APP_MIN_KB: u64 = 100 * 1024;

/// Format the full Windows Registry Editor key path for an installed application, if registry-backed.
pub fn registry_key_display_path(app: &InstalledApp) -> Option<String> {
    let (hive, view, key) = match &app.source {
        crate::AppSource::Registry { hive, view, key } => (*hive, *view, key.as_str()),
        crate::AppSource::Msi { product_code } => {
            let hive = match app.install_scope {
                InstallScope::CurrentUser => RegistryHive::CurrentUser,
                InstallScope::Machine => RegistryHive::LocalMachine,
            };
            (hive, RegistryView::Registry64, product_code.as_str())
        }
        crate::AppSource::Appx { .. } => return None,
    };
    let root = match hive {
        RegistryHive::LocalMachine => "HKEY_LOCAL_MACHINE",
        RegistryHive::CurrentUser => "HKEY_CURRENT_USER",
    };
    let branch = match (hive, view) {
        (RegistryHive::LocalMachine, RegistryView::Registry32) => {
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"
        }
        _ => r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    };
    Some(format!(r"{root}\{branch}\{key}"))
}

/// A search and category filter for installed applications.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppFilter {
    /// Whitespace-separated terms; every term must match somewhere.
    pub query: String,
    /// The category whose entries remain visible.
    pub category: AppCategory,
    /// Optional quick filter chip active in the toolbar.
    pub quick: QuickFilter,
    /// Inclusive `YYYYMMDD` threshold used by [`QuickFilter::Recent`].
    pub recent_cutoff_yyyymmdd: Option<u32>,
}

impl AppFilter {
    /// Create an empty filter for regular software.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty filter for one category.
    pub fn category(category: AppCategory) -> Self {
        Self {
            category,
            ..Self::default()
        }
    }

    /// Whether the application passes category, quick-filter, and search rules.
    pub fn matches(&self, app: &InstalledApp) -> bool {
        if !self.category.contains(app) {
            return false;
        }
        let quick_ok = match self.quick {
            QuickFilter::All => true,
            QuickFilter::Large => app
                .estimated_size_kb
                .is_some_and(|kb| kb >= LARGE_APP_MIN_KB),
            QuickFilter::Recent => {
                let parsed = app.install_date.as_deref().and_then(parse_install_date);
                match (parsed, self.recent_cutoff_yyyymmdd) {
                    (Some(date), Some(cutoff)) => date >= cutoff,
                    (Some(_), None) => true,
                    (None, _) => false,
                }
            }
            QuickFilter::MsiOnly => matches!(app.source, crate::AppSource::Msi { .. }),
            QuickFilter::ExeOnly => matches!(app.source, crate::AppSource::Registry { .. }),
            QuickFilter::CurrentUser => app.install_scope == InstallScope::CurrentUser,
            QuickFilter::AllUsers => app.install_scope == InstallScope::Machine,
        };
        if !quick_ok {
            return false;
        }

        let terms = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if terms.is_empty() {
            return true;
        }

        let haystack = search_text(app);
        terms.iter().all(|term| haystack.contains(term))
    }
}

/// Return indices into `apps` that pass the filter, in the requested order.
pub fn query_app_indices(apps: &[InstalledApp], filter: &AppFilter, sort: SortSpec) -> Vec<usize> {
    let mut indices = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| filter.matches(app).then_some(index))
        .collect::<Vec<_>>();
    sort_app_indices(apps, &mut indices, sort);
    indices
}

/// Sort indices into `apps` in place using the same deterministic rules.
pub fn sort_app_indices(apps: &[InstalledApp], indices: &mut [usize], sort: SortSpec) {
    indices.sort_by(|&left, &right| compare_apps(&apps[left], &apps[right], sort));
}

/// Compare two applications for display.
///
/// Missing values always sort last, regardless of direction. Ties fall back to
/// the display name and identifier so the order is stable across snapshots.
pub fn compare_apps(left: &InstalledApp, right: &InstalledApp, sort: SortSpec) -> Ordering {
    let direction = sort.direction;
    let primary = match sort.key {
        AppSortKey::Name => apply_direction(compare_text(&left.name, &right.name), direction),
        AppSortKey::Publisher => compare_optional(
            left.publisher.as_deref().map(str::to_lowercase),
            right.publisher.as_deref().map(str::to_lowercase),
            direction,
        ),
        AppSortKey::Version => compare_optional_custom(
            left.version.as_deref(),
            right.version.as_deref(),
            direction,
            |left, right| compare_versions(left, right),
        ),
        AppSortKey::Size => {
            compare_optional(left.estimated_size_kb, right.estimated_size_kb, direction)
        }
        AppSortKey::InstallDate => compare_optional(
            left.install_date.as_deref().and_then(parse_install_date),
            right.install_date.as_deref().and_then(parse_install_date),
            direction,
        ),
        AppSortKey::Scope => apply_direction(
            scope_rank(left.install_scope).cmp(&scope_rank(right.install_scope)),
            direction,
        ),
    };
    if primary != Ordering::Equal {
        return primary;
    }

    let by_name = compare_text(&left.name, &right.name);
    if by_name != Ordering::Equal {
        return by_name;
    }
    let by_publisher = compare_optional_text(left.publisher.as_deref(), right.publisher.as_deref());
    if by_publisher != Ordering::Equal {
        return by_publisher;
    }
    left.id.cmp(&right.id)
}

/// Parse the registry's `YYYYMMDD` install-date representation.
pub fn parse_install_date(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    let digits: String = match trimmed.len() {
        8 => trimmed.to_string(),
        10 if trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' => trimmed
            .chars()
            .filter(|character| *character != '-')
            .collect(),
        _ => return None,
    };
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let year = digits[0..4].parse::<u32>().ok()?;
    let month = digits[4..6].parse::<u32>().ok()?;
    let day = digits[6..8].parse::<u32>().ok()?;
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(year * 10_000 + month * 100 + day)
}

fn search_text(app: &InstalledApp) -> String {
    let mut text = String::new();
    push_field(&mut text, &app.name);
    if let Some(publisher) = &app.publisher {
        push_field(&mut text, publisher);
    }
    if let Some(version) = &app.version {
        push_field(&mut text, version);
    }
    if let Some(location) = &app.install_location {
        push_field(&mut text, &location.to_string_lossy());
    }
    if let Some(date) = &app.install_date {
        push_field(&mut text, date);
    }
    match &app.source {
        crate::AppSource::Msi { product_code } => {
            text.push_str("\nmsi");
            push_field(&mut text, product_code);
        }
        crate::AppSource::Registry { view, key, .. } => {
            text.push_str("\nregistry");
            push_field(
                &mut text,
                match view {
                    crate::RegistryView::Registry64 => "64",
                    crate::RegistryView::Registry32 => "32",
                },
            );
            push_field(&mut text, key);
        }
        crate::AppSource::Appx {
            family_name,
            full_name,
        } => {
            text.push_str("\nappx");
            push_field(&mut text, family_name);
            push_field(&mut text, full_name);
        }
    }
    text.to_lowercase()
}

fn push_field(text: &mut String, value: &str) {
    text.push('\n');
    text.push_str(value);
}

fn apply_direction(ordering: Ordering, direction: SortDirection) -> Ordering {
    match direction {
        SortDirection::Ascending => ordering,
        SortDirection::Descending => ordering.reverse(),
    }
}

fn compare_text(left: &str, right: &str) -> Ordering {
    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| left.cmp(right))
}

fn compare_optional<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => apply_direction(left.cmp(&right), direction),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_optional_custom<T>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
    compare: impl Fn(&T, &T) -> Ordering,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => apply_direction(compare(&left, &right), direction),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_optional_text(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => compare_text(left, right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn scope_rank(scope: InstallScope) -> u8 {
    match scope {
        InstallScope::Machine => 0,
        InstallScope::CurrentUser => 1,
    }
}

fn compare_versions(left: &str, right: &str) -> Ordering {
    let left_parts = version_parts(left);
    let right_parts = version_parts(right);
    for (left_part, right_part) in left_parts.iter().zip(right_parts.iter()) {
        let ordering = match (left_part, right_part) {
            (VersionPart::Number(left), VersionPart::Number(right)) => left.cmp(right),
            (VersionPart::Text(left), VersionPart::Text(right)) => compare_text(left, right),
            (VersionPart::Number(_), VersionPart::Text(_)) => Ordering::Greater,
            (VersionPart::Text(_), VersionPart::Number(_)) => Ordering::Less,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left_parts.len().cmp(&right_parts.len())
}

enum VersionPart {
    Number(u64),
    Text(String),
}

fn version_parts(version: &str) -> Vec<VersionPart> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut numeric = None;
    for character in version.chars() {
        let is_numeric = character.is_ascii_digit();
        if character.is_ascii_alphanumeric() {
            if numeric.is_some_and(|numeric| numeric != is_numeric) {
                push_version_part(&mut parts, &mut current, numeric.unwrap_or(false));
            }
            numeric = Some(is_numeric);
            current.push(character);
        } else if !current.is_empty() {
            push_version_part(&mut parts, &mut current, numeric.unwrap_or(false));
        }
    }
    if !current.is_empty() {
        push_version_part(&mut parts, &mut current, numeric.unwrap_or(false));
    }
    parts
}

fn push_version_part(parts: &mut Vec<VersionPart>, current: &mut String, numeric: bool) {
    let part = if numeric {
        current
            .parse::<u64>()
            .map(VersionPart::Number)
            .unwrap_or_else(|_| VersionPart::Text(current.clone()))
    } else {
        VersionPart::Text(current.clone())
    };
    parts.push(part);
    current.clear();
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{AppSource, RegistryHive, RegistryView};

    use super::*;

    fn app(id: &str, name: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    fn names<'a>(apps: &'a [InstalledApp], indices: &[usize]) -> Vec<&'a str> {
        indices
            .iter()
            .map(|&index| apps[index].name.as_str())
            .collect()
    }

    #[test]
    fn separates_software_components_updates_and_all() {
        let mut component = app("component", "Component");
        component.system_component = true;
        let mut update = app("update", "Update");
        update.is_update = true;
        let mut both = app("both", "Both");
        both.system_component = true;
        both.is_update = true;
        let mut store = app("store", "Store");
        store.source = AppSource::Appx {
            family_name: "Contoso.Store_8wekyb3d8bbwe".to_string(),
            full_name: "Contoso.Store_1.0.0.0_x64__8wekyb3d8bbwe".to_string(),
        };
        let apps = vec![app("regular", "Regular"), component, update, both, store];

        for (category, expected) in [
            (AppCategory::Software, vec!["Regular"]),
            (AppCategory::StoreApps, vec!["Store"]),
            (AppCategory::SystemComponents, vec!["Both", "Component"]),
            (AppCategory::Updates, vec!["Update"]),
            (
                AppCategory::All,
                vec!["Both", "Component", "Regular", "Store", "Update"],
            ),
        ] {
            let filter = AppFilter::category(category);
            let shown = query_app_indices(&apps, &filter, SortSpec::default());
            assert_eq!(names(&apps, &shown), expected, "{category:?}");
        }
    }

    #[test]
    fn system_components_and_updates_are_independent_of_installer_source() {
        let mut component = app("msi-component", "MSI Component");
        component.system_component = true;
        component.source = AppSource::Msi {
            product_code: "{11111111-1111-1111-1111-111111111111}".to_string(),
        };
        let mut update = app("msi-update", "MSI Update");
        update.is_update = true;
        update.source = AppSource::Msi {
            product_code: "{22222222-2222-2222-2222-222222222222}".to_string(),
        };

        assert!(AppCategory::SystemComponents.contains(&component));
        assert!(AppCategory::Updates.contains(&update));
        assert!(!AppCategory::Software.contains(&component));
        assert!(!AppCategory::Software.contains(&update));
    }

    #[test]
    fn search_requires_every_term_and_checks_multiple_fields() {
        let mut first = app("first", "Contoso Editor");
        first.publisher = Some("Contoso Labs".to_string());
        first.version = Some("2.4.1".to_string());
        first.install_location = Some(PathBuf::from(r"C:\Program Files\Contoso"));
        let mut second = app("second", "Fabrikam Viewer");
        second.publisher = Some("Fabrikam".to_string());
        let apps = vec![first, second];

        let filter = AppFilter {
            query: "contoso editor 2.4".to_string(),
            category: AppCategory::Software,
            ..AppFilter::default()
        };
        let matched = query_app_indices(&apps, &filter, SortSpec::default());
        assert_eq!(names(&apps, &matched), ["Contoso Editor"]);

        let filter = AppFilter {
            query: "fabrikam viewer".to_string(),
            ..AppFilter::new()
        };
        let matched = query_app_indices(&apps, &filter, SortSpec::default());
        assert_eq!(names(&apps, &matched), ["Fabrikam Viewer"]);
    }

    #[test]
    fn search_matches_install_location_and_source() {
        let mut entry = app("entry", "Contoso Tool");
        entry.install_location = Some(PathBuf::from(r"D:\Tools\Contoso"));
        let msi = InstalledApp {
            source: AppSource::Msi {
                product_code: "{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_string(),
            },
            ..app("msi", "Fabrikam Suite")
        };
        let apps = vec![entry, msi];

        let filter = AppFilter {
            query: r"d:\tools".to_string(),
            ..AppFilter::new()
        };
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &filter, SortSpec::default())
            ),
            ["Contoso Tool"]
        );

        let filter = AppFilter {
            query: "msi abcdef01".to_string(),
            ..AppFilter::new()
        };
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &filter, SortSpec::default())
            ),
            ["Fabrikam Suite"]
        );
    }

    #[test]
    fn sorts_numeric_fields_and_keeps_missing_values_last() {
        let mut small = app("small", "Small");
        small.estimated_size_kb = Some(512);
        let mut large = app("large", "Large");
        large.estimated_size_kb = Some(20_480);
        let missing = app("missing", "Missing");
        let apps = vec![small, missing, large];

        let ascending = SortSpec::new(AppSortKey::Size, SortDirection::Ascending);
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &AppFilter::new(), ascending)
            ),
            ["Small", "Large", "Missing"]
        );

        let descending = SortSpec::new(AppSortKey::Size, SortDirection::Descending);
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &AppFilter::new(), descending)
            ),
            ["Large", "Small", "Missing"]
        );
    }

    #[test]
    fn sorts_install_dates_chronologically() {
        let mut older = app("older", "Older");
        older.install_date = Some("20251231".to_string());
        let mut newer = app("newer", "Newer");
        newer.install_date = Some("20260102".to_string());
        let mut invalid = app("invalid", "Invalid");
        invalid.install_date = Some("20261340".to_string());
        let missing = app("missing", "Missing");
        let apps = vec![older, missing, newer, invalid];

        let sort = SortSpec::new(AppSortKey::InstallDate, SortDirection::Ascending);
        assert_eq!(
            names(&apps, &query_app_indices(&apps, &AppFilter::new(), sort)),
            ["Older", "Newer", "Invalid", "Missing"]
        );
    }

    #[test]
    fn compares_versions_naturally() {
        let mut older = app("older", "Older");
        older.version = Some("1.9.0".to_string());
        let mut newer = app("newer", "Newer");
        newer.version = Some("1.10.0".to_string());
        let mut prerelease = app("pre", "Prerelease");
        prerelease.version = Some("1.10.0-beta".to_string());
        let apps = vec![older, newer, prerelease];

        let sort = SortSpec::new(AppSortKey::Version, SortDirection::Ascending);
        assert_eq!(
            names(&apps, &query_app_indices(&apps, &AppFilter::new(), sort)),
            ["Older", "Newer", "Prerelease"]
        );
    }

    #[test]
    fn sorts_by_publisher_and_scope_with_deterministic_ties() {
        let mut alpha = app("b", "Alpha");
        alpha.publisher = Some("beta".to_string());
        let mut beta = app("a", "alpha");
        beta.publisher = Some("Beta".to_string());
        let mut gamma = app("c", "Gamma");
        gamma.publisher = Some("alpha".to_string());
        let mut current_user = app("d", "Delta");
        current_user.install_scope = InstallScope::CurrentUser;
        let apps = vec![alpha, beta, gamma, current_user];

        let by_publisher = SortSpec::new(AppSortKey::Publisher, SortDirection::Ascending);
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &AppFilter::new(), by_publisher)
            ),
            ["Gamma", "Alpha", "alpha", "Delta"]
        );

        let by_scope = SortSpec::new(AppSortKey::Scope, SortDirection::Ascending);
        assert_eq!(
            names(
                &apps,
                &query_app_indices(&apps, &AppFilter::new(), by_scope)
            ),
            ["Alpha", "alpha", "Gamma", "Delta"]
        );
    }

    #[test]
    fn parses_install_dates_in_both_supported_shapes() {
        assert_eq!(parse_install_date("20260102"), Some(20_260_102));
        assert_eq!(parse_install_date("2026-01-02"), Some(20_260_102));
        assert_eq!(parse_install_date("20261302"), None);
        assert_eq!(parse_install_date("not-a-date"), None);
        assert_eq!(parse_install_date(""), None);
    }

    #[test]
    fn parses_registry_application_ids() {
        assert_eq!(
            parse_registry_app_id("REGISTRY:hkcu:32:Contoso App_is1"),
            Some((
                RegistryHive::CurrentUser,
                RegistryView::Registry32,
                "Contoso App_is1".to_string(),
            ))
        );
        assert_eq!(
            parse_registry_app_id("registry:hklm:64:Contoso:Variant"),
            Some((
                RegistryHive::LocalMachine,
                RegistryView::Registry64,
                "Contoso:Variant".to_string(),
            ))
        );
        assert_eq!(parse_registry_app_id("msi:{guid}"), None);
        assert_eq!(parse_registry_app_id("registry:hkcu:64:"), None);
        assert_eq!(parse_registry_app_id("registry:hkcu:16:Contoso"), None);
        assert_eq!(parse_registry_app_id("registry:hkcu:64:a\\b"), None);
    }
}
