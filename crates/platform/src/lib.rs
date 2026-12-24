//! Windows platform bindings for unis.
//!
//! Every Win32/WinRT call lives here. On non-Windows targets the crate exposes
//! only `PlatformError::Unsupported` so shared crates can still be checked.

pub mod registry;

pub use registry::{UninstallEntry, UninstallRegistry, WindowsRegistry};

/// Whether this build targets Windows.
pub const IS_WINDOWS: bool = cfg!(target_os = "windows");

/// Error returned by platform operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("this operation requires Windows")]
    Unsupported,
    #[error("registry read failed for {key} (Windows error {code})")]
    Registry { key: String, code: u32 },
}
