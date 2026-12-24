//! Windows platform bindings for unis.
//!
//! Every Win32/WinRT call lives here. On non-Windows targets the crate exposes
//! only `PlatformError::Unsupported` so shared crates can still be checked.

pub mod elevation;
pub mod icons;
pub mod locations;
pub mod msi;
pub mod occupancy;
pub mod process;
pub mod registry;
pub mod snapshot;

pub use elevation::{
    ElevatedRunOutcome, ElevationBroker, PendingElevationFiles, WindowsElevationBroker,
    create_elevation_request, create_elevation_request_in, ipc_directory, read_elevation_request,
    read_elevation_request_in, read_elevation_response, remove_ipc_file, result_path_for,
    write_elevation_response,
};
pub use icons::{
    FileIconCache, IconCache, IconExtractor, IconImage, WindowsIconExtractor,
    default_icon_cache_dir, icon_cache_dir_with,
};
pub use locations::current_system_locations;
pub use msi::{MsiProduct, MsiProductSource, WindowsMsiProducts};
pub use occupancy::{OccupancyChecker, OccupancyLimits, WindowsOccupancyChecker};
pub use process::{
    NoopProcessObserver, ProcessObserver, ProcessRunOutcome, ProcessRunner, ProcessSpec,
    TimeoutDecision, WindowsProcessRunner,
};
pub use registry::{UninstallEntry, UninstallRegistry, WindowsRegistry};
pub use snapshot::{SnapshotLimits, SnapshotSource, WindowsSnapshotSource};

/// Whether this build targets Windows.
pub const IS_WINDOWS: bool = cfg!(target_os = "windows");

/// Error returned by platform operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    #[error("this operation requires Windows")]
    Unsupported,
    #[error("registry read failed for {key} (Windows error {code})")]
    Registry { key: String, code: u32 },
    #[error("MSI {operation} failed (Windows error {code})")]
    Msi { operation: &'static str, code: u32 },
    #[error("MSI property {property} exceeds the supported size")]
    MsiPropertyTooLarge { property: &'static str },
    #[error("process could not be started (Windows error {code})")]
    ProcessLaunch { code: u32 },
    #[error("the uninstaller requires administrator privileges")]
    ElevationRequired,
    #[error("elevation was cancelled")]
    ElevationCancelled,
    #[error("waiting for the process failed (Windows error {code})")]
    ProcessWait { code: u32 },
    #[error("the process cannot be terminated (Windows error {code})")]
    ProcessTerminate { code: u32 },
    #[error("the uninstaller path is not an absolute executable path")]
    InvalidProgram,
    #[error("the elevation helper failed with exit code {code}")]
    ElevationHelperFailed { code: u32 },
    #[error("the elevation helper returned an invalid response")]
    InvalidElevationResponse,
    #[error("IPC error: {reason}")]
    Ipc { reason: &'static str },
    #[error("no icon could be extracted from the file")]
    IconNotFound,
    #[error("icon extraction failed (Windows error {code})")]
    IconExtract { code: u32 },
    #[error("the icon data could not be decoded")]
    IconDecode,
    #[error("the extracted icon has an invalid size or pixel buffer")]
    IconInvalid,
    #[error("the icon cache could not be read or written")]
    IconCache,
    #[error("the snapshot could not read the filesystem")]
    SnapshotIo,
    #[error("the snapshot exceeded its safety limit")]
    SnapshotTooLarge,
    #[error("a snapshot root is invalid or too broad")]
    SnapshotInvalidRoot,
    #[error("the snapshot contained data that could not be decoded safely")]
    SnapshotInvalidData,
}

#[cfg(windows)]
pub(crate) fn windows_error_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        code & 0xFFFF
    } else {
        code
    }
}
