//! Turn raw platform entries into installed-application records.

use std::collections::HashSet;

use unis_core::{
    AppSource, InstallScope, InstalledApp, RegistryHive, RegistryView, is_product_code,
};
use unis_platform::registry::{UninstallEntry, UninstallRegistry, WindowsRegistry};

use crate::AppError;

/// Enumerate installed applications from the system registry.
pub fn list_installed() -> Result<Vec<InstalledApp>, AppError> {
    list_installed_from(&WindowsRegistry)
}

/// Enumerate installed applications from an injected source.
pub fn list_installed_from(
    source: &(impl UninstallRegistry + ?Sized),
) -> Result<Vec<InstalledApp>, AppError> {
    Ok(installed_apps_from_entries(
        source.read_uninstall_entries()?,
    ))
}

/// Map raw registry entries to sorted, de-duplicated application records.
pub fn installed_apps_from_entries(entries: Vec<UninstallEntry>) -> Vec<InstalledApp> {
    let mut apps: Vec<InstalledApp> = entries.into_iter().filter_map(app_from_entry).collect();
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| {
                install_scope_rank(left.install_scope).cmp(&install_scope_rank(right.install_scope))
            })
    });
    let mut seen = HashSet::new();
    apps.retain(|app| seen.insert(app.id.clone()));
    apps
}

fn app_from_entry(entry: UninstallEntry) -> Option<InstalledApp> {
    let name = entry.display_name.trim();
    if name.is_empty() {
        return None;
    }

    let is_update = is_update(&entry);
    let msi_product_code = (entry.windows_installer && is_product_code(&entry.key))
        .then(|| entry.key.trim().to_string());
    let (id, source) = match msi_product_code {
        Some(product_code) => (
            format!("msi:{}", product_code.to_ascii_lowercase()),
            AppSource::Msi { product_code },
        ),
        None => (
            format!(
                "registry:{}:{}:{}",
                hive_slug(entry.hive),
                view_slug(entry.view),
                entry.key
            ),
            AppSource::Registry {
                hive: entry.hive,
                view: entry.view,
                key: entry.key.clone(),
            },
        ),
    };

    Some(InstalledApp {
        id,
        name: name.to_string(),
        version: non_empty(entry.display_version),
        publisher: non_empty(entry.publisher),
        install_location: non_empty(entry.install_location).map(Into::into),
        display_icon: non_empty(entry.display_icon),
        uninstall_string: non_empty(entry.uninstall_string),
        quiet_uninstall_string: non_empty(entry.quiet_uninstall_string),
        estimated_size_kb: entry.estimated_size_kb.map(u64::from),
        install_date: non_empty(entry.install_date),
        source,
        install_scope: install_scope(entry.hive),
        system_component: entry.system_component,
        is_update,
    })
}

fn install_scope(hive: RegistryHive) -> InstallScope {
    match hive {
        RegistryHive::CurrentUser => InstallScope::CurrentUser,
        RegistryHive::LocalMachine => InstallScope::Machine,
    }
}

fn install_scope_rank(scope: InstallScope) -> u8 {
    match scope {
        InstallScope::Machine => 0,
        InstallScope::CurrentUser => 1,
    }
}

fn is_update(entry: &UninstallEntry) -> bool {
    let has_parent = entry
        .parent_key_name
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if has_parent {
        return true;
    }
    entry.release_type.as_deref().is_some_and(|value| {
        let lower = value.to_ascii_lowercase();
        lower.contains("update") || lower.contains("hotfix") || lower.contains("security")
    })
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn hive_slug(hive: RegistryHive) -> &'static str {
    match hive {
        RegistryHive::CurrentUser => "hkcu",
        RegistryHive::LocalMachine => "hklm",
    }
}

fn view_slug(view: RegistryView) -> &'static str {
    match view {
        RegistryView::Registry64 => "64",
        RegistryView::Registry32 => "32",
    }
}

#[cfg(test)]
mod tests {
    use unis_platform::PlatformError;

    use super::*;

    struct FakeRegistry(Result<Vec<UninstallEntry>, PlatformError>);

    impl UninstallRegistry for FakeRegistry {
        fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError> {
            self.0.clone()
        }
    }

    fn entry(key: &str, name: &str) -> UninstallEntry {
        UninstallEntry {
            hive: RegistryHive::LocalMachine,
            view: RegistryView::Registry64,
            key: key.to_string(),
            display_name: name.to_string(),
            display_version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            release_type: None,
            parent_key_name: None,
            system_component: false,
            windows_installer: false,
        }
    }

    #[test]
    fn maps_registry_fields() {
        let mut raw = entry("Contoso App_is1", "  Contoso App  ");
        raw.hive = RegistryHive::CurrentUser;
        raw.view = RegistryView::Registry32;
        raw.display_version = Some("1.2.3".to_string());
        raw.publisher = Some("Contoso".to_string());
        raw.install_location = Some(r"C:\Program Files\Contoso".to_string());
        raw.display_icon = Some(r"C:\Program Files\Contoso\app.exe,0".to_string());
        raw.uninstall_string = Some(r"C:\Program Files\Contoso\unins000.exe".to_string());
        raw.quiet_uninstall_string = Some(r"C:\Program Files\Contoso\unins000.exe /S".to_string());
        raw.estimated_size_kb = Some(2048);
        raw.install_date = Some("20260102".to_string());

        let apps = installed_apps_from_entries(vec![raw]);
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.id, "registry:hkcu:32:Contoso App_is1");
        assert_eq!(app.name, "Contoso App");
        assert_eq!(app.version.as_deref(), Some("1.2.3"));
        assert_eq!(app.publisher.as_deref(), Some("Contoso"));
        assert_eq!(
            app.install_location.as_deref(),
            Some(std::path::Path::new(r"C:\Program Files\Contoso"))
        );
        assert_eq!(app.estimated_size_kb, Some(2048));
        assert_eq!(
            app.source,
            AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry32,
                key: "Contoso App_is1".to_string(),
            }
        );
        assert_eq!(app.install_scope, InstallScope::CurrentUser);
    }

    #[test]
    fn skips_entries_without_display_name() {
        let apps = installed_apps_from_entries(vec![entry("Empty", "   "), entry("Real", "Real")]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Real");
    }

    #[test]
    fn blanks_optional_values() {
        let mut raw = entry("Contoso", "Contoso");
        raw.publisher = Some("  ".to_string());
        raw.install_location = Some(String::new());

        let apps = installed_apps_from_entries(vec![raw]);
        assert_eq!(apps[0].publisher, None);
        assert_eq!(apps[0].install_location, None);
    }

    #[test]
    fn detects_system_components_and_updates() {
        let mut component = entry("Component", "Component");
        component.system_component = true;
        let mut security = entry("Hotfix", "Security Update KB123");
        security.release_type = Some("Security Update".to_string());
        let mut child = entry("Child", "Child");
        child.parent_key_name = Some("OperatingSystem".to_string());
        let mut regular = entry("Regular", "Regular");
        regular.release_type = Some(String::new());

        let apps = installed_apps_from_entries(vec![component, security, child, regular]);
        let component = apps.iter().find(|app| app.name == "Component").unwrap();
        let security = apps
            .iter()
            .find(|app| app.name == "Security Update KB123")
            .unwrap();
        let child = apps.iter().find(|app| app.name == "Child").unwrap();
        let regular = apps.iter().find(|app| app.name == "Regular").unwrap();
        assert!(component.system_component);
        assert!(security.is_update);
        assert!(child.is_update);
        assert!(!regular.is_update);
        assert!(!regular.system_component);
    }

    #[test]
    fn maps_windows_installer_product_code_to_msi_source() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut msi = entry(guid, "Contoso MSI");
        msi.windows_installer = true;
        let mut installer_flag_without_guid = entry("Contoso Exe", "Contoso EXE");
        installer_flag_without_guid.windows_installer = true;

        let apps = installed_apps_from_entries(vec![msi, installer_flag_without_guid]);
        let msi_app = apps.iter().find(|app| app.name == "Contoso MSI").unwrap();
        assert_eq!(
            msi_app.source,
            AppSource::Msi {
                product_code: guid.to_string()
            }
        );
        assert_eq!(msi_app.id, format!("msi:{}", guid.to_ascii_lowercase()));

        let exe_app = apps.iter().find(|app| app.name == "Contoso EXE").unwrap();
        assert!(matches!(exe_app.source, AppSource::Registry { .. }));
    }

    #[test]
    fn dedupes_msi_entries_across_views() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut first = entry(guid, "Contoso MSI");
        first.windows_installer = true;
        let mut second = first.clone();
        second.view = RegistryView::Registry32;

        let apps = installed_apps_from_entries(vec![first, second]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, format!("msi:{}", guid.to_ascii_lowercase()));
    }

    #[test]
    fn dedupes_msi_entries_with_machine_scope_preferred() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut user = entry(guid, "Contoso MSI");
        user.windows_installer = true;
        user.hive = RegistryHive::CurrentUser;
        let mut machine = entry(guid, "Contoso MSI");
        machine.windows_installer = true;

        let apps = installed_apps_from_entries(vec![user, machine]);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].install_scope, InstallScope::Machine);
    }

    #[test]
    fn sorts_case_insensitively() {
        let apps = installed_apps_from_entries(vec![
            entry("z", "zeta"),
            entry("b", "Beta"),
            entry("a", "alpha"),
        ]);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Beta", "zeta"]);
    }

    #[test]
    fn list_installed_from_propagates_platform_errors() {
        let source = FakeRegistry(Err(PlatformError::Unsupported));
        let result = list_installed_from(&source);
        assert!(matches!(
            result,
            Err(AppError::Platform(PlatformError::Unsupported))
        ));
    }

    #[test]
    fn list_installed_from_uses_injected_source() {
        let source = FakeRegistry(Ok(vec![entry("Contoso", "Contoso")]));
        let apps = list_installed_from(&source).expect("entries");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Contoso");
    }
}
