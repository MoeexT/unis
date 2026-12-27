//! User-registered portable app directories and strict shared container-root protection.
//!
//! Lets users register portable-tool folders (e.g. `D:\PortableTools`) so top-level child apps
//! inside them are discovered with association scanning, quarantine backup, and guided removal,
//! while guaranteeing the container root itself can NEVER be targeted as a single app.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{AppSource, InstallScope, InstalledApp, SystemLocations, is_hard_forbidden_path};

/// Discovered top-level portable app inside a user-registered portable directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableAppEntry {
    pub id: String,
    pub name: String,
    pub container_root: PathBuf,
    pub app_folder: PathBuf,
    pub primary_executable: Option<PathBuf>,
    pub estimated_size_kb: Option<u64>,
}

impl PortableAppEntry {
    /// Convert a discovered portable app into a read-only [`InstalledApp`] view item.
    pub fn to_installed_app(&self) -> InstalledApp {
        InstalledApp {
            id: self.id.clone(),
            name: self.name.clone(),
            version: None,
            publisher: Some("Portable".to_string()),
            install_location: Some(self.app_folder.clone()),
            display_icon: self
                .primary_executable
                .as_ref()
                .map(|p| p.display().to_string()),
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: self.estimated_size_kb,
            install_date: None,
            source: AppSource::Registry {
                hive: crate::RegistryHive::CurrentUser,
                view: crate::RegistryView::Registry64,
                key: format!("portable:{}", self.name),
            },
            install_scope: InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        }
    }
}

/// Normalize a path string for case-insensitive Windows root comparisons.
fn norm(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn standard_protected_locations() -> SystemLocations {
    SystemLocations {
        windows_dir: Some(PathBuf::from(r"C:\Windows")),
        program_files: Some(PathBuf::from(r"C:\Program Files")),
        program_files_x86: Some(PathBuf::from(r"C:\Program Files (x86)")),
        program_data: Some(PathBuf::from(r"C:\ProgramData")),
        ..SystemLocations::default()
    }
}

/// Validate whether a folder may be registered as a portable-apps container root.
/// Rejects empty paths, drive roots, Windows/System32/Program Files roots, and user profile roots.
pub fn validate_portable_root_registration(root: &str) -> Result<String, &'static str> {
    let trimmed = root.trim().trim_end_matches(['\\', '/']);
    if trimmed.len() < 4 || !trimmed.as_bytes().get(1).is_some_and(|b| *b == b':') {
        return Err("portable root must be an absolute local directory (e.g. D:\\PortableTools)");
    }
    if is_hard_forbidden_path(Path::new(trimmed), &standard_protected_locations()) {
        return Err(
            "protected Windows or user-profile root cannot be registered as a portable root",
        );
    }
    Ok(trimmed.to_string())
}

/// Return `true` if `candidate_path` equals (or is an ancestor of) any registered portable
/// container root. Such paths MUST NEVER be deleted as a single app target!
pub fn is_protected_portable_container(candidate_path: &str, registered_roots: &[String]) -> bool {
    let cand = norm(candidate_path);
    if cand.is_empty() {
        return true;
    }
    for root in registered_roots {
        let r = norm(root);
        if r.is_empty() {
            continue;
        }
        if cand == r {
            return true;
        }
        // Ancestor of a registered container root (e.g. `D:` or `D:\Tools` when `D:\Tools\Portable` is registered).
        if r.starts_with(&format!("{cand}\\")) {
            return true;
        }
    }
    false
}

/// Return `true` only when `app_folder` is a direct child directory strictly inside `container_root`
/// and NOT itself a registered container root or hard-forbidden OS root.
pub fn is_safe_portable_child_target(app_folder: &str, registered_roots: &[String]) -> bool {
    if is_hard_forbidden_path(Path::new(app_folder), &standard_protected_locations())
        || is_protected_portable_container(app_folder, registered_roots)
    {
        return false;
    }
    let cand = norm(app_folder);
    registered_roots.iter().any(|root| {
        let r = norm(root);
        if let Some(rest) = cand.strip_prefix(&format!("{r}\\")) {
            !rest.is_empty() && !rest.contains('\\')
        } else {
            false
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_roots_are_strictly_protected_while_direct_children_are_allowed() {
        let roots = vec![r"D:\PortableTools".to_string()];
        assert!(is_protected_portable_container(r"D:\PortableTools", &roots));
        assert!(is_protected_portable_container(
            r"d:\portabletools\",
            &roots
        ));
        assert!(is_protected_portable_container(r"D:", &roots));
        assert!(!is_protected_portable_container(
            r"D:\PortableTools\ContosoPad",
            &roots
        ));

        assert!(!is_safe_portable_child_target(r"D:\PortableTools", &roots));
        assert!(is_safe_portable_child_target(
            r"D:\PortableTools\ContosoPad",
            &roots
        ));
        assert!(!is_safe_portable_child_target(
            r"D:\PortableTools\ContosoPad\sub",
            &roots
        ));
        assert!(validate_portable_root_registration(r"C:\Windows\System32").is_err());
        assert!(validate_portable_root_registration(r"D:\PortableTools").is_ok());
    }
}
