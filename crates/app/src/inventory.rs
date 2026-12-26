//! Turn raw platform entries into installed-application records.

use std::collections::{BTreeMap, HashSet, btree_map::Entry};

use unis_core::{
    AppSource, AppxPackage, InstallScope, InstalledApp, RegistryHive, RegistryView,
    installed_apps_from_appx, is_product_code,
};
use unis_platform::{
    AppxPackageSource, MsiProduct, MsiProductSource, WindowsAppxPackages, WindowsMsiProducts,
    registry::{UninstallEntry, UninstallRegistry, WindowsRegistry},
};

use crate::AppError;

/// Enumerate installed applications from the registry, Windows Installer, and
/// the current user's AppX/MSIX packages.
pub fn list_installed() -> Result<Vec<InstalledApp>, AppError> {
    list_installed_from_all(&WindowsRegistry, &WindowsMsiProducts, &WindowsAppxPackages)
}

/// Enumerate registry and MSI applications from injected sources.
pub fn list_installed_from(
    registry: &(impl UninstallRegistry + ?Sized),
    msi: &(impl MsiProductSource + ?Sized),
) -> Result<Vec<InstalledApp>, AppError> {
    let entries = registry.read_uninstall_entries()?;
    let msi_products = msi.read_msi_products()?;
    Ok(installed_apps_from_sources(entries, msi_products))
}

/// Enumerate registry, MSI, and AppX/MSIX applications from injected sources.
pub fn list_installed_from_all(
    registry: &(impl UninstallRegistry + ?Sized),
    msi: &(impl MsiProductSource + ?Sized),
    appx: &(impl AppxPackageSource + ?Sized),
) -> Result<Vec<InstalledApp>, AppError> {
    let entries = registry.read_uninstall_entries()?;
    let msi_products = msi.read_msi_products()?;
    let appx_packages = appx.read_appx_packages()?;
    Ok(installed_apps_from_all_sources(
        entries,
        msi_products,
        appx_packages,
    ))
}

/// Map raw registry entries to sorted, de-duplicated application records.
pub fn installed_apps_from_entries(entries: Vec<UninstallEntry>) -> Vec<InstalledApp> {
    installed_apps_from_sources(entries, Vec::new())
}

/// Merge registry entries and MSI products into sorted, de-duplicated records.
pub fn installed_apps_from_sources(
    entries: Vec<UninstallEntry>,
    msi_products: Vec<MsiProduct>,
) -> Vec<InstalledApp> {
    installed_apps_from_all_sources(entries, msi_products, Vec::new())
}

/// Merge registry entries, MSI products, and AppX/MSIX packages into sorted,
/// de-duplicated records.
pub fn installed_apps_from_all_sources(
    entries: Vec<UninstallEntry>,
    msi_products: Vec<MsiProduct>,
    appx_packages: Vec<AppxPackage>,
) -> Vec<InstalledApp> {
    let products = index_msi_products(msi_products);
    let mut apps = Vec::with_capacity(entries.len().saturating_add(products.len()));

    for entry in entries {
        let product_code = registry_msi_product_code(&entry, &products);
        let product = product_code
            .as_deref()
            .and_then(|code| products.get(&code.to_ascii_lowercase()));
        let Some(mut app) = app_from_entry(entry, product_code) else {
            continue;
        };
        if let Some(product) = product {
            fill_missing_msi_metadata(&mut app, product);
        }
        apps.push(app);
    }

    let mut represented: HashSet<String> = apps
        .iter()
        .filter_map(|app| match &app.source {
            AppSource::Msi { product_code } => Some(product_code.to_ascii_lowercase()),
            AppSource::Registry { .. } | AppSource::Appx { .. } => None,
        })
        .collect();
    for (normalized_code, product) in &products {
        if represented.contains(normalized_code) {
            continue;
        }
        if let Some(app) = app_from_msi_product(product) {
            represented.insert(normalized_code.clone());
            apps.push(app);
        }
    }

    apps.extend(installed_apps_from_appx(appx_packages));
    apps.sort_by(|left, right| {
        left.id.cmp(&right.id).then_with(|| {
            install_scope_rank(left.install_scope).cmp(&install_scope_rank(right.install_scope))
        })
    });
    let mut seen = HashSet::new();
    apps.retain(|app| seen.insert(app.id.clone()));
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| {
                install_scope_rank(left.install_scope).cmp(&install_scope_rank(right.install_scope))
            })
    });
    apps
}

fn index_msi_products(products: Vec<MsiProduct>) -> BTreeMap<String, MsiProduct> {
    let mut indexed = BTreeMap::new();
    for mut product in products {
        let code = product.product_code.trim().to_string();
        if !is_product_code(&code) {
            continue;
        }
        let normalized = code.to_ascii_lowercase();
        product.product_code = code;
        match indexed.entry(normalized) {
            Entry::Vacant(entry) => {
                entry.insert(product);
            }
            Entry::Occupied(mut entry) => {
                if install_scope_rank(product.install_scope)
                    < install_scope_rank(entry.get().install_scope)
                {
                    entry.insert(product);
                }
            }
        }
    }
    indexed
}

fn registry_msi_product_code(
    entry: &UninstallEntry,
    products: &BTreeMap<String, MsiProduct>,
) -> Option<String> {
    let key = entry.key.trim();
    (is_product_code(key)
        && (entry.windows_installer || products.contains_key(&key.to_ascii_lowercase())))
    .then(|| key.to_string())
}

fn app_from_entry(entry: UninstallEntry, msi_product_code: Option<String>) -> Option<InstalledApp> {
    let name = entry.display_name.trim();
    if name.is_empty() {
        return None;
    }

    let is_update = is_update(&entry);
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

fn app_from_msi_product(product: &MsiProduct) -> Option<InstalledApp> {
    let name = product.display_name.trim();
    let product_code = product.product_code.trim();
    if name.is_empty() || !is_product_code(product_code) {
        return None;
    }
    Some(InstalledApp {
        id: format!("msi:{}", product_code.to_ascii_lowercase()),
        name: name.to_string(),
        version: non_empty(product.version.clone()),
        publisher: non_empty(product.publisher.clone()),
        install_location: non_empty(product.install_location.clone()).map(Into::into),
        display_icon: non_empty(product.display_icon.clone()),
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: non_empty(product.install_date.clone()),
        source: AppSource::Msi {
            product_code: product_code.to_string(),
        },
        install_scope: product.install_scope,
        system_component: false,
        is_update: false,
    })
}

fn fill_missing_msi_metadata(app: &mut InstalledApp, product: &MsiProduct) {
    fill_missing_string(&mut app.version, product.version.as_deref());
    fill_missing_string(&mut app.publisher, product.publisher.as_deref());
    if app.install_location.is_none() {
        app.install_location = product
            .install_location
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(Into::into);
    }
    fill_missing_string(&mut app.display_icon, product.display_icon.as_deref());
    fill_missing_string(&mut app.install_date, product.install_date.as_deref());
}

fn fill_missing_string(target: &mut Option<String>, candidate: Option<&str>) {
    if target.is_none() {
        *target = candidate
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
    }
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
    use unis_core::{PlannedUninstallCommand, UninstallMode, UninstallPlan};
    use unis_platform::{MsiProduct, MsiProductSource, PlatformError};

    use super::*;

    struct FakeRegistry(Result<Vec<UninstallEntry>, PlatformError>);

    impl UninstallRegistry for FakeRegistry {
        fn read_uninstall_entries(&self) -> Result<Vec<UninstallEntry>, PlatformError> {
            self.0.clone()
        }
    }

    struct FakeMsiProducts(Result<Vec<MsiProduct>, PlatformError>);

    impl MsiProductSource for FakeMsiProducts {
        fn read_msi_products(&self) -> Result<Vec<MsiProduct>, PlatformError> {
            self.0.clone()
        }
    }

    struct FakeAppxPackages(Result<Vec<AppxPackage>, PlatformError>);

    impl AppxPackageSource for FakeAppxPackages {
        fn read_appx_packages(&self) -> Result<Vec<AppxPackage>, PlatformError> {
            self.0.clone()
        }
    }

    fn appx_package(name: &str, display_name: &str) -> AppxPackage {
        AppxPackage {
            name: name.to_string(),
            display_name: display_name.to_string(),
            publisher: "Contoso Labs".to_string(),
            publisher_id: "8wekyb3d8bbwe".to_string(),
            version: "2.4.1.0".to_string(),
            family_name: format!("{name}_8wekyb3d8bbwe"),
            full_name: format!("{name}_2.4.1.0_x64__8wekyb3d8bbwe"),
            is_framework: false,
            is_resource_package: false,
            is_bundle: false,
            is_system: false,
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

    fn msi_product(product_code: &str, name: &str, scope: InstallScope) -> MsiProduct {
        MsiProduct {
            product_code: product_code.to_string(),
            display_name: name.to_string(),
            version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            install_date: None,
            install_scope: scope,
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
        user.display_name = "A Contoso MSI".to_string();
        let mut machine = entry(guid, "Z Contoso MSI");
        machine.windows_installer = true;

        let apps = installed_apps_from_entries(vec![user, machine]);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].install_scope, InstallScope::Machine);
        assert_eq!(apps[0].name, "Z Contoso MSI");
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
        let msi = FakeMsiProducts(Ok(Vec::new()));
        let result = list_installed_from(&source, &msi);
        assert!(matches!(
            result,
            Err(AppError::Platform(PlatformError::Unsupported))
        ));
    }

    #[test]
    fn list_installed_from_propagates_msi_errors() {
        let registry = FakeRegistry(Ok(Vec::new()));
        let msi = FakeMsiProducts(Err(PlatformError::Msi {
            operation: "test",
            code: 5,
        }));

        let result = list_installed_from(&registry, &msi);

        assert!(matches!(
            result,
            Err(AppError::Platform(PlatformError::Msi {
                operation: "test",
                code: 5
            }))
        ));
    }

    #[test]
    fn list_installed_from_uses_injected_source() {
        let source = FakeRegistry(Ok(vec![entry("Contoso", "Contoso")]));
        let msi = FakeMsiProducts(Ok(Vec::new()));
        let apps = list_installed_from(&source, &msi).expect("entries");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Contoso");
    }

    #[test]
    fn adds_installed_msi_products_missing_from_registry() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut product = msi_product(guid, "  Contoso MSI  ", InstallScope::Machine);
        product.version = Some("2.4.1".to_string());
        product.publisher = Some("Contoso".to_string());
        product.install_location = Some(r"C:\Program Files\Contoso MSI".to_string());
        product.display_icon = Some(r"C:\Program Files\Contoso MSI\app.exe,0".to_string());
        product.install_date = Some("20260102".to_string());

        let apps = installed_apps_from_sources(Vec::new(), vec![product]);

        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.id, format!("msi:{}", guid.to_ascii_lowercase()));
        assert_eq!(app.name, "Contoso MSI");
        assert_eq!(app.version.as_deref(), Some("2.4.1"));
        assert_eq!(app.publisher.as_deref(), Some("Contoso"));
        assert_eq!(
            app.install_location.as_deref(),
            Some(std::path::Path::new(r"C:\Program Files\Contoso MSI"))
        );
        assert_eq!(app.install_scope, InstallScope::Machine);
        assert_eq!(
            app.source,
            AppSource::Msi {
                product_code: guid.to_string()
            }
        );
    }

    #[test]
    fn enriches_and_reclassifies_registry_entry_from_msi_enumeration() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let raw = entry(guid, "Contoso MSI");
        let mut product = msi_product(guid, "Contoso MSI", InstallScope::Machine);
        product.version = Some("2.4.1".to_string());
        product.publisher = Some("Contoso".to_string());
        product.install_location = Some(r"C:\Program Files\Contoso MSI".to_string());
        product.display_icon = Some(r"C:\Program Files\Contoso MSI\app.exe,0".to_string());
        product.install_date = Some("20260102".to_string());

        let apps = installed_apps_from_sources(vec![raw], vec![product]);

        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert!(matches!(app.source, AppSource::Msi { .. }));
        assert_eq!(app.version.as_deref(), Some("2.4.1"));
        assert_eq!(app.publisher.as_deref(), Some("Contoso"));
        assert_eq!(
            app.install_location.as_deref(),
            Some(std::path::Path::new(r"C:\Program Files\Contoso MSI"))
        );
        assert_eq!(
            app.display_icon.as_deref(),
            Some(r"C:\Program Files\Contoso MSI\app.exe,0")
        );
        assert_eq!(app.install_date.as_deref(), Some("20260102"));
    }

    #[test]
    fn dedupes_registry_entry_and_msi_product_case_insensitively() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut raw = entry(&guid.to_ascii_lowercase(), "Contoso MSI");
        raw.display_version = Some("registry version".to_string());
        let mut product = msi_product(guid, "Contoso MSI", InstallScope::Machine);
        product.version = Some("msi version".to_string());

        let apps = installed_apps_from_sources(vec![raw], vec![product]);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Contoso MSI");
        assert_eq!(apps[0].version.as_deref(), Some("registry version"));
        assert_eq!(apps[0].id, format!("msi:{}", guid.to_ascii_lowercase()));
    }

    #[test]
    fn prefers_machine_msi_product_for_duplicate_contexts() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let mut user = msi_product(guid, "Contoso MSI", InstallScope::CurrentUser);
        user.version = Some("user version".to_string());
        let mut machine = msi_product(guid, "Contoso MSI", InstallScope::Machine);
        machine.version = Some("machine version".to_string());

        let apps = installed_apps_from_sources(Vec::new(), vec![user, machine]);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].install_scope, InstallScope::Machine);
        assert_eq!(apps[0].version.as_deref(), Some("machine version"));
    }

    #[test]
    fn standalone_msi_product_builds_silent_machine_plan() {
        let guid = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
        let product = msi_product(guid, "Contoso MSI", InstallScope::Machine);
        let apps = installed_apps_from_sources(Vec::new(), vec![product]);

        let plan = UninstallPlan::build(&apps[0], UninstallMode::Silent).expect("MSI plan");

        assert!(plan.requires_elevation);
        assert_eq!(
            plan.command,
            PlannedUninstallCommand::Msi {
                product_code: guid.to_string()
            }
        );
    }

    #[test]
    fn list_installed_from_all_includes_user_facing_appx_packages() {
        let registry = FakeRegistry(Ok(vec![entry("Contoso", "Contoso Editor")]));
        let msi = FakeMsiProducts(Ok(Vec::new()));
        let mut framework = appx_package("Contoso.Framework", "Contoso Framework");
        framework.is_framework = true;
        let mut system = appx_package("Contoso.Shell", "Contoso Shell");
        system.is_system = true;
        let appx = FakeAppxPackages(Ok(vec![
            framework,
            system,
            appx_package("Contoso.Notes", "Contoso Notes"),
        ]));

        let apps = list_installed_from_all(&registry, &msi, &appx).expect("installed apps");

        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Contoso Editor");
        assert_eq!(apps[1].name, "Contoso Notes");
        assert_eq!(apps[1].id, "appx:Contoso.Notes_8wekyb3d8bbwe");
        assert_eq!(apps[1].install_scope, InstallScope::CurrentUser);
        assert!(matches!(apps[1].source, AppSource::Appx { .. }));
        assert!(apps[1].uninstall_string.is_none());
    }

    #[test]
    fn list_installed_from_all_propagates_appx_errors() {
        let registry = FakeRegistry(Ok(Vec::new()));
        let msi = FakeMsiProducts(Ok(Vec::new()));
        let appx = FakeAppxPackages(Err(PlatformError::AppxEnumeration));

        let result = list_installed_from_all(&registry, &msi, &appx);

        assert!(matches!(
            result,
            Err(AppError::Platform(PlatformError::AppxEnumeration))
        ));
    }
}
