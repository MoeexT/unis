//! Read-only probes used to verify the state left by a vendor uninstaller.

use std::path::Path;

use crate::PlatformError;

pub trait InstallationProbe {
    fn exists(&self, path: &Path) -> Result<bool, PlatformError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsInstallationProbe;

impl InstallationProbe for WindowsInstallationProbe {
    fn exists(&self, path: &Path) -> Result<bool, PlatformError> {
        path.try_exists().map_err(|_| PlatformError::VerificationIo)
    }
}
