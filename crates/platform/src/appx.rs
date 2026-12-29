//! Read-only AppX/MSIX package enumeration for the current user and the
//! Windows Settings handoff for managing those packages.

use unis_core::AppxPackage;

use crate::PlatformError;

/// Source of current-user AppX/MSIX packages.
///
/// Tests inject an in-memory implementation; production code uses
/// [`WindowsAppxPackages`].
pub trait AppxPackageSource {
    /// Read every package registered for the current user.
    fn read_appx_packages(&self) -> Result<Vec<AppxPackage>, PlatformError>;
}

/// Port for removing a verified current-user AppX/MSIX package by exact full name.
pub trait AppxPackageRemover {
    fn remove_appx_package(&self, full_name: &str) -> Result<(), PlatformError>;
}

/// The real Windows package manager for the current user.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsAppxPackages;

/// Open Windows Settings at Apps & features so the user can manage Store and
/// MSIX packages there.
pub fn open_apps_and_features_settings() -> Result<(), PlatformError> {
    open_settings_uri()
}

#[cfg(windows)]
fn open_settings_uri() -> Result<(), PlatformError> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    // SAFETY: all strings are static UTF-16 literals that outlive the call, and
    // the shell only opens the documented settings URI without elevation.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:appsfeatures"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if shell_execute_succeeded(result.0 as isize) {
        Ok(())
    } else {
        Err(PlatformError::OpenSettingsFailed)
    }
}

#[cfg(not(windows))]
fn open_settings_uri() -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported)
}

/// `ShellExecuteW` returns a value greater than 32 on success.
fn shell_execute_succeeded(result: isize) -> bool {
    result > 32
}

#[cfg(windows)]
mod system {
    use unis_core::AppxPackage;
    use windows::ApplicationModel::{Package, PackageSignatureKind};
    use windows::Management::Deployment::PackageManager;
    use windows::core::{HSTRING, init_mta};

    use super::{AppxPackageRemover, AppxPackageSource, WindowsAppxPackages};
    use crate::PlatformError;

    impl AppxPackageRemover for WindowsAppxPackages {
        fn remove_appx_package(&self, full_name: &str) -> Result<(), PlatformError> {
            let trimmed = full_name.trim();
            if trimmed.is_empty() || trimmed.contains('\0') {
                return Err(PlatformError::InvalidProgram);
            }
            if let Some(sandbox) = std::env::var_os("UNIS_SANDBOX_ROOT").filter(|v| !v.is_empty()) {
                let dir = std::path::PathBuf::from(sandbox).join("appx");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("last_removed.txt"), trimmed);
                return Ok(());
            }
            init_mta().map_err(|_| PlatformError::AppxEnumeration)?;
            let manager = PackageManager::new().map_err(|_| PlatformError::AppxEnumeration)?;
            let op = manager
                .RemovePackageAsync(&HSTRING::from(trimmed))
                .map_err(|_| PlatformError::AppxEnumeration)?;
            let result = op.join().map_err(|_| PlatformError::AppxEnumeration)?;
            let err_code = result.ExtendedErrorCode().unwrap_or_default();
            if err_code.is_err() {
                return Err(PlatformError::ProcessLaunch {
                    code: err_code.0 as u32,
                });
            }
            Ok(())
        }
    }

    impl AppxPackageSource for WindowsAppxPackages {
        fn read_appx_packages(&self) -> Result<Vec<AppxPackage>, PlatformError> {
            init_mta().map_err(|_| PlatformError::AppxEnumeration)?;
            let manager = PackageManager::new().map_err(|_| PlatformError::AppxEnumeration)?;
            // An empty user security id enumerates the calling user's packages
            // and needs no administrative privileges.
            let packages = manager
                .FindPackagesByUserSecurityId(&HSTRING::new())
                .map_err(|_| PlatformError::AppxEnumeration)?;
            let mut records = Vec::new();
            for package in packages {
                if let Some(record) = read_package(&package) {
                    records.push(record);
                }
            }
            Ok(records)
        }
    }

    fn read_package(package: &Package) -> Option<AppxPackage> {
        let id = package.Id().ok()?;
        let family_name = id
            .FamilyName()
            .map(|value| value.to_string_lossy())
            .unwrap_or_default();
        if family_name.trim().is_empty() {
            return None;
        }
        let version = id
            .Version()
            .map(|version| {
                format!(
                    "{}.{}.{}.{}",
                    version.Major, version.Minor, version.Build, version.Revision
                )
            })
            .unwrap_or_default();
        Some(AppxPackage {
            name: id
                .Name()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default(),
            display_name: package
                .DisplayName()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default(),
            publisher: package
                .PublisherDisplayName()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default(),
            publisher_id: id
                .PublisherId()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default(),
            version,
            family_name,
            full_name: id
                .FullName()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default(),
            is_framework: package.IsFramework().unwrap_or(false),
            is_resource_package: package.IsResourcePackage().unwrap_or(false),
            is_bundle: package.IsBundle().unwrap_or(false),
            is_system: package
                .SignatureKind()
                .map(|kind| kind == PackageSignatureKind::System)
                .unwrap_or(false),
        })
    }
}

#[cfg(not(windows))]
impl AppxPackageSource for WindowsAppxPackages {
    fn read_appx_packages(&self) -> Result<Vec<AppxPackage>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(not(windows))]
impl AppxPackageRemover for WindowsAppxPackages {
    fn remove_appx_package(&self, _full_name: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_execute_success_threshold_matches_win32_contract() {
        assert!(!shell_execute_succeeded(0));
        assert!(!shell_execute_succeeded(32));
        assert!(shell_execute_succeeded(33));
        assert!(shell_execute_succeeded(42));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "reads installed AppX/MSIX packages from the real system"]
    fn enumerates_real_appx_packages() {
        let packages = WindowsAppxPackages
            .read_appx_packages()
            .expect("AppX packages");
        // Fresh server images and new user profiles can legitimately have no
        // registered packages, so only the shape of each returned record is checked.
        for package in &packages {
            assert!(!package.family_name.trim().is_empty());
        }
    }
}
