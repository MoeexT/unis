//! Pure normalization for AppX/MSIX packages in the installed-app inventory.

use serde::{Deserialize, Serialize};

use crate::{AppSource, InstallScope, InstalledApp};

/// A package record read read-only from the Windows package manager for the
/// current user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppxPackage {
    /// Package name without the publisher and architecture, e.g. `Contoso.Notes`.
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub publisher_id: String,
    #[serde(default)]
    pub version: String,
    pub family_name: String,
    pub full_name: String,
    #[serde(default)]
    pub is_framework: bool,
    #[serde(default)]
    pub is_resource_package: bool,
    #[serde(default)]
    pub is_bundle: bool,
    #[serde(default)]
    pub is_system: bool,
}

impl AppxPackage {
    /// Whether the package is a user-facing app rather than a framework,
    /// resource, bundle, or system package.
    pub fn is_listed(&self) -> bool {
        !self.is_framework && !self.is_resource_package && !self.is_bundle && !self.is_system
    }

    /// The display name, falling back to the package name when the package
    /// manager only reports an unresolved resource reference.
    pub fn display_name(&self) -> Option<&str> {
        usable_text(&self.display_name).or_else(|| usable_text(&self.name))
    }

    /// The publisher display name, falling back to the publisher id.
    pub fn publisher_name(&self) -> Option<&str> {
        usable_text(&self.publisher).or_else(|| usable_text(&self.publisher_id))
    }
}

/// Convert user-facing packages to installed-app records; frameworks,
/// resource packages, bundles, and system packages are filtered out.
pub fn installed_apps_from_appx(
    packages: impl IntoIterator<Item = AppxPackage>,
) -> Vec<InstalledApp> {
    packages
        .into_iter()
        .filter_map(installed_app_from_appx)
        .collect()
}

/// Convert one package when it is a user-facing app.
pub fn installed_app_from_appx(package: AppxPackage) -> Option<InstalledApp> {
    if !package.is_listed() {
        return None;
    }
    let family_name = package.family_name.trim();
    if family_name.is_empty() {
        return None;
    }
    Some(InstalledApp {
        id: format!("appx:{family_name}"),
        name: package.display_name()?.to_string(),
        version: usable_text(&package.version).map(str::to_string),
        publisher: package.publisher_name().map(str::to_string),
        install_location: None,
        display_icon: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        estimated_size_kb: None,
        install_date: None,
        source: AppSource::Appx {
            family_name: family_name.to_string(),
            full_name: package.full_name.trim().to_string(),
        },
        install_scope: InstallScope::CurrentUser,
        system_component: false,
        is_update: false,
    })
}

fn usable_text(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && !is_resource_reference(trimmed)).then_some(trimmed)
}

fn is_resource_reference(value: &str) -> bool {
    value.starts_with("ms-resource:") || value.starts_with("@{")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, family: &str) -> AppxPackage {
        AppxPackage {
            name: name.to_string(),
            display_name: "Contoso Notes".to_string(),
            publisher: "Contoso Labs".to_string(),
            publisher_id: "8wekyb3d8bbwe".to_string(),
            version: "2.4.1.0".to_string(),
            family_name: family.to_string(),
            full_name: format!("{name}_2.4.1.0_x64__8wekyb3d8bbwe"),
            is_framework: false,
            is_resource_package: false,
            is_bundle: false,
            is_system: false,
        }
    }

    #[test]
    fn converts_user_facing_packages_to_installed_apps() {
        let apps = installed_apps_from_appx(vec![package(
            "Contoso.Notes",
            "Contoso.Notes_8wekyb3d8bbwe",
        )]);
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.id, "appx:Contoso.Notes_8wekyb3d8bbwe");
        assert_eq!(app.name, "Contoso Notes");
        assert_eq!(app.version.as_deref(), Some("2.4.1.0"));
        assert_eq!(app.publisher.as_deref(), Some("Contoso Labs"));
        assert_eq!(app.install_scope, InstallScope::CurrentUser);
        assert!(app.uninstall_string.is_none());
        assert!(app.quiet_uninstall_string.is_none());
        assert_eq!(
            app.source,
            AppSource::Appx {
                family_name: "Contoso.Notes_8wekyb3d8bbwe".to_string(),
                full_name: "Contoso.Notes_2.4.1.0_x64__8wekyb3d8bbwe".to_string(),
            }
        );
    }

    #[test]
    fn filters_framework_resource_bundle_and_system_packages() {
        let mut framework = package("Contoso.Framework", "Contoso.Framework_8wekyb3d8bbwe");
        framework.is_framework = true;
        let mut resource = package("Contoso.Notes", "Contoso.Notes_8wekyb3d8bbwe");
        resource.is_resource_package = true;
        let mut bundle = package("Contoso.Bundle", "Contoso.Bundle_8wekyb3d8bbwe");
        bundle.is_bundle = true;
        let mut system = package("Contoso.Shell", "Contoso.Shell_8wekyb3d8bbwe");
        system.is_system = true;
        let apps = installed_apps_from_appx(vec![
            framework,
            resource,
            bundle,
            system,
            package("Contoso.Notes", "Contoso.Notes_8wekyb3d8bbwe"),
        ]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Contoso Notes");
    }

    #[test]
    fn falls_back_to_package_name_and_publisher_id_for_resource_references() {
        let mut record = package("Contoso.Notes", "Contoso.Notes_8wekyb3d8bbwe");
        record.display_name =
            "@{Contoso.Notes_2.4.1.0_x64__8wekyb3d8bbwe?ms-resource://Contoso.Notes/AppName}"
                .to_string();
        record.publisher = "ms-resource://Contoso.Notes/Publisher".to_string();
        let app = installed_app_from_appx(record).expect("installed app");
        assert_eq!(app.name, "Contoso.Notes");
        assert_eq!(app.publisher.as_deref(), Some("8wekyb3d8bbwe"));
    }

    #[test]
    fn rejects_packages_without_a_family_name() {
        assert!(installed_app_from_appx(package("Contoso.Notes", "  ")).is_none());
    }
}
