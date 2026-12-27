//! One-time elevated helper IPC and process launch.

use std::path::{Path, PathBuf};
use std::time::Duration;

use unis_core::{
    ElevatedCleanupRequest, ElevatedCleanupResponse, ElevationRequest, ElevationResponse,
};

use crate::PlatformError;
use crate::process::ProcessObserver;

const MAX_IPC_FILE_BYTES: u64 = 64 * 1024;
const MAX_CLEANUP_IPC_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ELEVATED_CLEANUP_TARGETS: usize = 4_096;
const TOKEN_HEX_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingElevationFiles {
    pub request_path: PathBuf,
    pub result_path: PathBuf,
}

#[derive(Debug)]
pub struct OpenedElevationRequest {
    pub request_path: PathBuf,
    pub result_path: PathBuf,
    pub request: ElevationRequest,
}

#[derive(Debug)]
pub struct OpenedCleanupElevationRequest {
    pub request_path: PathBuf,
    pub result_path: PathBuf,
    pub request: ElevatedCleanupRequest,
}

pub trait CleanupElevationBroker {
    fn run_cleanup(
        &self,
        request: &ElevatedCleanupRequest,
    ) -> Result<ElevatedCleanupResponse, PlatformError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsCleanupElevationBroker;

impl CleanupElevationBroker for WindowsCleanupElevationBroker {
    fn run_cleanup(
        &self,
        request: &ElevatedCleanupRequest,
    ) -> Result<ElevatedCleanupResponse, PlatformError> {
        platform_elevate_cleanup(request)
    }
}

pub fn is_current_process_elevated() -> bool {
    platform_is_elevated()
}

#[cfg(not(windows))]
fn platform_is_elevated() -> bool {
    false
}

#[cfg(windows)]
fn platform_is_elevated() -> bool {
    windows_elevation::is_current_process_elevated()
}

#[cfg(not(windows))]
fn platform_elevate_cleanup(
    _request: &ElevatedCleanupRequest,
) -> Result<ElevatedCleanupResponse, PlatformError> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
fn platform_elevate_cleanup(
    request: &ElevatedCleanupRequest,
) -> Result<ElevatedCleanupResponse, PlatformError> {
    windows_elevation::run_cleanup(request)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevatedRunOutcome {
    Exited { exit_code: u32 },
    LaunchFailed { code: Option<u32> },
    TimedOut { process_left_running: bool },
    StoppedWaiting { process_left_running: bool },
}

pub trait ElevationBroker {
    fn run(
        &self,
        request: &ElevationRequest,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ElevatedRunOutcome, PlatformError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsElevationBroker;

impl ElevationBroker for WindowsElevationBroker {
    fn run(
        &self,
        request: &ElevationRequest,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ElevatedRunOutcome, PlatformError> {
        platform_elevate(request, timeout, observer)
    }
}

#[cfg(not(windows))]
fn platform_elevate(
    _request: &ElevationRequest,
    _timeout: Option<Duration>,
    _observer: &mut dyn ProcessObserver,
) -> Result<ElevatedRunOutcome, PlatformError> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
fn platform_elevate(
    request: &ElevationRequest,
    timeout: Option<Duration>,
    observer: &mut dyn ProcessObserver,
) -> Result<ElevatedRunOutcome, PlatformError> {
    windows_elevation::run(request, timeout, observer)
}

pub fn ipc_directory() -> Result<PathBuf, PlatformError> {
    platform_ipc_directory()
}

#[cfg(windows)]
fn platform_ipc_directory() -> Result<PathBuf, PlatformError> {
    windows_elevation::ipc_directory()
}

#[cfg(not(windows))]
fn platform_ipc_directory() -> Result<PathBuf, PlatformError> {
    Err(PlatformError::Unsupported)
}

pub fn create_elevation_request(
    request: &ElevationRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    let root = ipc_directory()?;
    create_elevation_request_in(&root, request)
}

pub fn read_elevation_request(
    request_path: &Path,
) -> Result<OpenedElevationRequest, PlatformError> {
    let root = ipc_directory()?;
    read_elevation_request_in(&root, request_path)
}

pub fn create_elevation_request_in(
    root: &Path,
    request: &ElevationRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    platform_create_request(root, request)
}

#[cfg(windows)]
fn platform_create_request(
    root: &Path,
    request: &ElevationRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    windows_elevation::create_request(root, request)
}

#[cfg(not(windows))]
fn platform_create_request(
    _root: &Path,
    _request: &ElevationRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
pub fn read_elevation_request_in(
    root: &Path,
    request_path: &Path,
) -> Result<OpenedElevationRequest, PlatformError> {
    windows_elevation::read_request(root, request_path)
}

#[cfg(not(windows))]
pub fn read_elevation_request_in(
    _root: &Path,
    _request_path: &Path,
) -> Result<OpenedElevationRequest, PlatformError> {
    Err(PlatformError::Unsupported)
}

pub fn write_elevation_response(
    result_path: &Path,
    response: &ElevationResponse,
) -> Result<(), PlatformError> {
    write_response(result_path, response)
}

fn write_response(result_path: &Path, response: &ElevationResponse) -> Result<(), PlatformError> {
    if !response.is_valid() {
        return Err(PlatformError::Ipc {
            reason: "invalid response",
        });
    }
    let bytes = serde_json::to_vec(response).map_err(|_| PlatformError::Ipc {
        reason: "cannot encode response",
    })?;
    if bytes.len() as u64 > MAX_IPC_FILE_BYTES {
        return Err(PlatformError::Ipc {
            reason: "response is too large",
        });
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(result_path)
        .map_err(|_| PlatformError::Ipc {
            reason: "cannot create response",
        })?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|_| PlatformError::Ipc {
        reason: "cannot write response",
    })
}

pub fn read_elevation_response(result_path: &Path) -> Result<ElevationResponse, PlatformError> {
    read_response(result_path)
}

pub fn create_cleanup_elevation_request(
    request: &ElevatedCleanupRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    let root = ipc_directory()?;
    create_cleanup_elevation_request_in(&root, request)
}

pub fn create_cleanup_elevation_request_in(
    root: &Path,
    request: &ElevatedCleanupRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    platform_create_cleanup_request(root, request)
}

#[cfg(windows)]
fn platform_create_cleanup_request(
    root: &Path,
    request: &ElevatedCleanupRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    windows_elevation::create_cleanup_request(root, request)
}

#[cfg(not(windows))]
fn platform_create_cleanup_request(
    _root: &Path,
    _request: &ElevatedCleanupRequest,
) -> Result<PendingElevationFiles, PlatformError> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
pub fn read_cleanup_elevation_request_in(
    root: &Path,
    request_path: &Path,
) -> Result<OpenedCleanupElevationRequest, PlatformError> {
    windows_elevation::read_cleanup_request(root, request_path)
}

#[cfg(not(windows))]
pub fn read_cleanup_elevation_request_in(
    _root: &Path,
    _request_path: &Path,
) -> Result<OpenedCleanupElevationRequest, PlatformError> {
    Err(PlatformError::Unsupported)
}

pub fn write_cleanup_elevation_response(
    result_path: &Path,
    response: &ElevatedCleanupResponse,
) -> Result<(), PlatformError> {
    let bytes = serde_json::to_vec(response).map_err(|_| PlatformError::Ipc {
        reason: "cannot encode response",
    })?;
    if bytes.len() as u64 > MAX_CLEANUP_IPC_FILE_BYTES {
        return Err(PlatformError::Ipc {
            reason: "response is too large",
        });
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(result_path)
        .map_err(|_| PlatformError::Ipc {
            reason: "cannot create response",
        })?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|_| PlatformError::Ipc {
        reason: "cannot write response",
    })
}

pub fn read_cleanup_elevation_response(
    result_path: &Path,
) -> Result<ElevatedCleanupResponse, PlatformError> {
    let bytes = read_limited_ipc_file(
        result_path,
        MAX_CLEANUP_IPC_FILE_BYTES,
        "cannot read response",
        "response is too large",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| PlatformError::Ipc {
        reason: "invalid response",
    })
}

fn read_response(result_path: &Path) -> Result<ElevationResponse, PlatformError> {
    let bytes = read_small_file(result_path, "cannot read response", "response is too large")?;
    let response: ElevationResponse =
        serde_json::from_slice(&bytes).map_err(|_| PlatformError::Ipc {
            reason: "invalid response",
        })?;
    if !response.is_valid() {
        return Err(PlatformError::Ipc {
            reason: "invalid response",
        });
    }
    Ok(response)
}

pub fn result_path_for(request_path: &Path) -> Result<PathBuf, PlatformError> {
    let file_name = request_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(PlatformError::Ipc {
            reason: "invalid request name",
        })?;
    let token = parse_request_name(file_name)?;
    let parent = request_path.parent().ok_or(PlatformError::Ipc {
        reason: "invalid request path",
    })?;
    Ok(parent.join(format!("unis-{token}.result.json")))
}

pub fn remove_ipc_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(windows)]
mod windows_elevation {
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use unis_core::{
        ELEVATION_PROTOCOL_VERSION, ElevatedCleanupRequest, ElevatedCleanupResponse,
        ElevationRequest, ElevationResponse,
    };
    use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE};
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessId, OpenProcessToken};
    use windows::Win32::UI::Shell::{
        FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
        SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{
        MAX_CLEANUP_IPC_FILE_BYTES, MAX_ELEVATED_CLEANUP_TARGETS, MAX_IPC_FILE_BYTES,
        OpenedCleanupElevationRequest, OpenedElevationRequest, PendingElevationFiles,
        TOKEN_HEX_LEN, parse_request_name, read_cleanup_elevation_response, read_limited_ipc_file,
        read_response,
    };
    use crate::elevation::ElevatedRunOutcome;
    use crate::process::ProcessObserver;
    use crate::process::windows_process::{self, OwnedHandle, WaitOutcome, quote_argument};
    use crate::{PlatformError, windows_error_code};

    pub(super) fn is_current_process_elevated() -> bool {
        let mut token = HANDLE::default();
        // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle and `token`
        // is a valid writable out-pointer.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) };
        if opened.is_err() || token.is_invalid() {
            return false;
        }
        let token = OwnedHandle(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        // SAFETY: `token` is a valid queryable token handle and `elevation`
        // matches the `TokenElevation` buffer size.
        let queried = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &raw mut returned,
            )
        };
        queried.is_ok() && elevation.TokenIsElevated != 0
    }

    struct CoTaskMemory(PWSTR);

    impl Drop for CoTaskMemory {
        fn drop(&mut self) {
            // SAFETY: the pointer was allocated by SHGetKnownFolderPath and is
            // released exactly once by this guard.
            unsafe {
                CoTaskMemFree(Some(self.0.0 as *const c_void));
            }
        }
    }

    struct ComApartment {
        initialized: bool,
    }

    impl ComApartment {
        fn new() -> Self {
            // SAFETY: no reserved pointer is supplied and the thread selects an
            // apartment model before using ShellExecuteExW.
            let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                initialized: result.0 >= 0,
            }
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: this guard initialized COM on the current thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    pub(super) fn ipc_directory() -> Result<PathBuf, PlatformError> {
        // SAFETY: the known-folder ID is static and no access token is passed.
        let raw =
            unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None) }
                .map_err(|_| PlatformError::Ipc {
                    reason: "cannot locate local application data",
                })?;
        let memory = CoTaskMemory(raw);
        // SAFETY: SHGetKnownFolderPath returned a valid NUL-terminated string
        // which remains allocated until `memory` is dropped.
        let path = unsafe { memory.0.to_string() }.map_err(|_| PlatformError::Ipc {
            reason: "local application data path is invalid",
        })?;
        Ok(PathBuf::from(path).join("unis").join("ipc"))
    }

    pub(super) fn create_request(
        root: &Path,
        request: &ElevationRequest,
    ) -> Result<PendingElevationFiles, PlatformError> {
        validate_request(request)?;
        std::fs::create_dir_all(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot create IPC directory",
        })?;
        let root = std::fs::canonicalize(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot resolve IPC directory",
        })?;
        let token = random_token()?;
        let request_path = root.join(format!("unis-{token}.request.json"));
        let result_path = root.join(format!("unis-{token}.result.json"));
        let bytes = serde_json::to_vec(request).map_err(|_| PlatformError::Ipc {
            reason: "cannot encode request",
        })?;
        if bytes.len() as u64 > MAX_IPC_FILE_BYTES {
            return Err(PlatformError::Ipc {
                reason: "request is too large",
            });
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&request_path)
            .map_err(|_| PlatformError::Ipc {
                reason: "cannot create request",
            })?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|_| {
            let _ = std::fs::remove_file(&request_path);
            PlatformError::Ipc {
                reason: "cannot write request",
            }
        })?;
        Ok(PendingElevationFiles {
            request_path,
            result_path,
        })
    }

    pub(super) fn read_request(
        root: &Path,
        request_path: &Path,
    ) -> Result<OpenedElevationRequest, PlatformError> {
        let root = std::fs::canonicalize(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot resolve IPC directory",
        })?;
        let canonical = std::fs::canonicalize(request_path).map_err(|_| PlatformError::Ipc {
            reason: "cannot open request",
        })?;
        let original_name = request_path.file_name();
        if canonical.parent() != Some(root.as_path())
            || original_name.is_none()
            || canonical.file_name() != original_name
        {
            return Err(PlatformError::Ipc {
                reason: "request is outside the IPC directory",
            });
        }
        let file_name =
            canonical
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or(PlatformError::Ipc {
                    reason: "invalid request name",
                })?;
        let token = parse_request_name(file_name)?.to_string();
        let bytes =
            super::read_small_file(&canonical, "cannot read request", "request is too large")?;
        let request: ElevationRequest =
            serde_json::from_slice(&bytes).map_err(|_| PlatformError::Ipc {
                reason: "invalid request",
            })?;
        validate_request(&request)?;
        Ok(OpenedElevationRequest {
            request_path: canonical,
            result_path: root.join(format!("unis-{token}.result.json")),
            request,
        })
    }

    fn validate_request(request: &ElevationRequest) -> Result<(), PlatformError> {
        if request.version != ELEVATION_PROTOCOL_VERSION
            || request.app_id.is_empty()
            || request.app_id.len() > 2048
            || request.app_id.contains('\0')
        {
            return Err(PlatformError::Ipc {
                reason: "invalid request",
            });
        }
        Ok(())
    }

    fn random_token() -> Result<String, PlatformError> {
        let mut bytes = [0u8; 16];
        // SAFETY: the output buffer is writable and the system-preferred RNG
        // requires no algorithm handle.
        let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status.0 < 0 {
            return Err(PlatformError::Ipc {
                reason: "cannot generate IPC name",
            });
        }
        let mut token = String::with_capacity(TOKEN_HEX_LEN);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut token, "{byte:02x}");
        }
        Ok(token)
    }

    pub(super) fn run(
        request: &ElevationRequest,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ElevatedRunOutcome, PlatformError> {
        let executable = std::env::current_exe().map_err(|_| PlatformError::Ipc {
            reason: "cannot locate unis executable",
        })?;
        let pending = super::create_elevation_request(request)?;
        let executable = wide(executable.as_os_str());
        let verb = wide(OsStr::new("runas"));
        let parameters_text = format!(
            "{} {}",
            quote_argument("--elevated"),
            quote_argument(&pending.request_path.to_string_lossy())
        );
        let parameters = wide(OsStr::new(&parameters_text));

        let _com = ComApartment::new();
        let mut execute = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(executable.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            nShow: 0,
            ..SHELLEXECUTEINFOW::default()
        };
        // SAFETY: the structure contains pointers to live NUL-terminated strings
        // and is valid for the duration of the ShellExecuteExW call.
        if let Err(error) = unsafe { ShellExecuteExW(&mut execute) } {
            super::remove_ipc_file(&pending.request_path);
            let code = windows_error_code(&error);
            return if code == ERROR_CANCELLED.0 {
                Err(PlatformError::ElevationCancelled)
            } else {
                Err(PlatformError::ProcessLaunch { code })
            };
        }
        if execute.hProcess.is_invalid() {
            super::remove_ipc_file(&pending.request_path);
            return Err(PlatformError::Ipc {
                reason: "elevation helper did not return a process handle",
            });
        }

        let process = OwnedHandle(execute.hProcess);
        let mut job = windows_process::create_job();
        if let Some(job_handle) = &job {
            // SAFETY: both handles are valid and refer to the elevated helper.
            if unsafe { AssignProcessToJobObject(job_handle.0, process.0) }.is_err() {
                job = None;
            }
        }
        // SAFETY: the process handle came from ShellExecuteExW.
        let pid = unsafe { GetProcessId(process.0) };
        observer.on_started(pid);

        let wait = match windows_process::wait_for_process(
            process.0,
            job.as_ref().map(|handle| handle.0),
            timeout,
            pid,
            observer,
        ) {
            Ok(wait) => wait,
            Err(error) => {
                let _ = windows_process::terminate_process_only(process.0);
                let _ = windows_process::wait_until_exit(process.0);
                super::remove_ipc_file(&pending.request_path);
                super::remove_ipc_file(&pending.result_path);
                return Err(error);
            }
        };
        match wait {
            WaitOutcome::Exited(code) => {
                if code != 0 {
                    super::remove_ipc_file(&pending.request_path);
                    super::remove_ipc_file(&pending.result_path);
                    return Err(PlatformError::ElevationHelperFailed { code });
                }
                let response = read_response(&pending.result_path);
                super::remove_ipc_file(&pending.request_path);
                super::remove_ipc_file(&pending.result_path);
                let response = response?;
                Ok(response_outcome(response))
            }
            WaitOutcome::TimedOut => {
                // Stop tracking the wrapper without terminating its job. The
                // uninstaller remains running while IPC files can be cleaned.
                let _ = windows_process::terminate_process_only(process.0);
                let _ = windows_process::wait_until_exit(process.0);
                super::remove_ipc_file(&pending.request_path);
                super::remove_ipc_file(&pending.result_path);
                Ok(ElevatedRunOutcome::TimedOut {
                    process_left_running: true,
                })
            }
            WaitOutcome::StoppedWaiting => {
                let _ = windows_process::terminate_process_only(process.0);
                let _ = windows_process::wait_until_exit(process.0);
                super::remove_ipc_file(&pending.request_path);
                super::remove_ipc_file(&pending.result_path);
                Ok(ElevatedRunOutcome::StoppedWaiting {
                    process_left_running: true,
                })
            }
            WaitOutcome::TerminatedAfterTimeout => {
                super::remove_ipc_file(&pending.request_path);
                super::remove_ipc_file(&pending.result_path);
                Ok(ElevatedRunOutcome::TimedOut {
                    process_left_running: false,
                })
            }
        }
    }

    fn response_outcome(response: ElevationResponse) -> ElevatedRunOutcome {
        match (response.exit_code, response.launch_error_code) {
            (Some(code), None) => ElevatedRunOutcome::Exited { exit_code: code },
            (None, Some(code)) => ElevatedRunOutcome::LaunchFailed { code: Some(code) },
            _ => ElevatedRunOutcome::LaunchFailed { code: None },
        }
    }

    pub(super) fn create_cleanup_request(
        root: &Path,
        request: &ElevatedCleanupRequest,
    ) -> Result<PendingElevationFiles, PlatformError> {
        validate_cleanup_request(request)?;
        std::fs::create_dir_all(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot create IPC directory",
        })?;
        let root = std::fs::canonicalize(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot resolve IPC directory",
        })?;
        let token = random_token()?;
        let request_path = root.join(format!("unis-{token}.request.json"));
        let result_path = root.join(format!("unis-{token}.result.json"));
        let bytes = serde_json::to_vec(request).map_err(|_| PlatformError::Ipc {
            reason: "cannot encode request",
        })?;
        if bytes.len() as u64 > MAX_CLEANUP_IPC_FILE_BYTES {
            return Err(PlatformError::Ipc {
                reason: "request is too large",
            });
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&request_path)
            .map_err(|_| PlatformError::Ipc {
                reason: "cannot create request",
            })?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|_| {
            let _ = std::fs::remove_file(&request_path);
            PlatformError::Ipc {
                reason: "cannot write request",
            }
        })?;
        Ok(PendingElevationFiles {
            request_path,
            result_path,
        })
    }

    pub(super) fn read_cleanup_request(
        root: &Path,
        request_path: &Path,
    ) -> Result<OpenedCleanupElevationRequest, PlatformError> {
        let root = std::fs::canonicalize(root).map_err(|_| PlatformError::Ipc {
            reason: "cannot resolve IPC directory",
        })?;
        let canonical = std::fs::canonicalize(request_path).map_err(|_| PlatformError::Ipc {
            reason: "cannot open request",
        })?;
        let original_name = request_path.file_name();
        if canonical.parent() != Some(root.as_path())
            || original_name.is_none()
            || canonical.file_name() != original_name
        {
            return Err(PlatformError::Ipc {
                reason: "request is outside the IPC directory",
            });
        }
        let file_name =
            canonical
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or(PlatformError::Ipc {
                    reason: "invalid request name",
                })?;
        let token = parse_request_name(file_name)?.to_string();
        let bytes = read_limited_ipc_file(
            &canonical,
            MAX_CLEANUP_IPC_FILE_BYTES,
            "cannot read request",
            "request is too large",
        )?;
        let request: ElevatedCleanupRequest =
            serde_json::from_slice(&bytes).map_err(|_| PlatformError::Ipc {
                reason: "invalid request",
            })?;
        validate_cleanup_request(&request)?;
        Ok(OpenedCleanupElevationRequest {
            request_path: canonical,
            result_path: root.join(format!("unis-{token}.result.json")),
            request,
        })
    }

    fn validate_cleanup_request(request: &ElevatedCleanupRequest) -> Result<(), PlatformError> {
        if request.version != ELEVATION_PROTOCOL_VERSION
            || request.targets.is_empty()
            || request.targets.len() > MAX_ELEVATED_CLEANUP_TARGETS
            || !request.backup_root.is_absolute()
        {
            return Err(PlatformError::Ipc {
                reason: "invalid request",
            });
        }
        Ok(())
    }

    pub(super) fn run_cleanup(
        request: &ElevatedCleanupRequest,
    ) -> Result<ElevatedCleanupResponse, PlatformError> {
        let executable = std::env::current_exe().map_err(|_| PlatformError::Ipc {
            reason: "cannot locate unis executable",
        })?;
        let pending = super::create_cleanup_elevation_request(request)?;
        let executable = wide(executable.as_os_str());
        let verb = wide(OsStr::new("runas"));
        let parameters_text = format!(
            "{} {}",
            quote_argument("--elevated-cleanup"),
            quote_argument(&pending.request_path.to_string_lossy())
        );
        let parameters = wide(OsStr::new(&parameters_text));

        let _com = ComApartment::new();
        let mut execute = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(executable.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            nShow: 0,
            ..SHELLEXECUTEINFOW::default()
        };
        // SAFETY: the structure contains pointers to live NUL-terminated strings
        // and is valid for the duration of the ShellExecuteExW call.
        if let Err(error) = unsafe { ShellExecuteExW(&mut execute) } {
            super::remove_ipc_file(&pending.request_path);
            let code = windows_error_code(&error);
            return if code == ERROR_CANCELLED.0 {
                Err(PlatformError::ElevationCancelled)
            } else {
                Err(PlatformError::ProcessLaunch { code })
            };
        }
        if execute.hProcess.is_invalid() {
            super::remove_ipc_file(&pending.request_path);
            return Err(PlatformError::Ipc {
                reason: "elevation helper did not return a process handle",
            });
        }
        let process = OwnedHandle(execute.hProcess);
        // SAFETY: the process handle came from ShellExecuteExW.
        let pid = unsafe { GetProcessId(process.0) };
        let mut observer = crate::process::NoopProcessObserver;
        let wait = windows_process::wait_for_process(process.0, None, None, pid, &mut observer);
        let response = match wait {
            Ok(WaitOutcome::Exited(0)) => read_cleanup_elevation_response(&pending.result_path),
            Ok(WaitOutcome::Exited(code)) => Err(PlatformError::ElevationHelperFailed { code }),
            Ok(_) => Err(PlatformError::ElevationHelperFailed { code: 1 }),
            Err(error) => Err(error),
        };
        super::remove_ipc_file(&pending.request_path);
        super::remove_ipc_file(&pending.result_path);
        response
    }

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }
}

fn parse_request_name(file_name: &str) -> Result<&str, PlatformError> {
    let token = file_name
        .strip_prefix("unis-")
        .and_then(|name| name.strip_suffix(".request.json"))
        .ok_or(PlatformError::Ipc {
            reason: "invalid request name",
        })?;
    if token.len() != TOKEN_HEX_LEN
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(PlatformError::Ipc {
            reason: "invalid request name",
        });
    }
    Ok(token)
}

fn read_small_file(
    path: &Path,
    open_reason: &'static str,
    size_reason: &'static str,
) -> Result<Vec<u8>, PlatformError> {
    read_limited_ipc_file(path, MAX_IPC_FILE_BYTES, open_reason, size_reason)
}

fn read_limited_ipc_file(
    path: &Path,
    max_bytes: u64,
    open_reason: &'static str,
    size_reason: &'static str,
) -> Result<Vec<u8>, PlatformError> {
    use std::io::Read as _;

    let file = std::fs::File::open(path).map_err(|_| PlatformError::Ipc {
        reason: open_reason,
    })?;
    let metadata = file.metadata().map_err(|_| PlatformError::Ipc {
        reason: open_reason,
    })?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(PlatformError::Ipc {
            reason: size_reason,
        });
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PlatformError::Ipc {
            reason: open_reason,
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(PlatformError::Ipc {
            reason: size_reason,
        });
    }
    Ok(bytes)
}

#[cfg(all(test, windows))]
mod tests {
    use std::io::Write;

    use tempfile::tempdir;
    use unis_core::{ElevationRequest, ElevationResponse, UninstallMode};

    use super::*;

    #[test]
    fn request_round_trips_inside_ipc_root() {
        let directory = tempdir().expect("tempdir");
        let request =
            ElevationRequest::uninstall("registry:hklm:64:Contoso", UninstallMode::Silent);

        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");
        let opened =
            read_elevation_request_in(directory.path(), &pending.request_path).expect("request");

        assert_eq!(opened.request, request);
        assert_eq!(opened.request_path, pending.request_path);
        assert_eq!(opened.result_path, pending.result_path);
        assert_eq!(
            result_path_for(&pending.request_path).expect("result path"),
            pending.result_path
        );
    }

    #[test]
    fn rejects_request_outside_ipc_root() {
        let root = tempdir().expect("root");
        let other = tempdir().expect("other");
        let request =
            ElevationRequest::uninstall("registry:hklm:64:Contoso", UninstallMode::Silent);
        let pending = create_elevation_request_in(other.path(), &request).expect("request file");

        let error = read_elevation_request_in(root.path(), &pending.request_path)
            .expect_err("outside path must fail");

        assert!(matches!(error, PlatformError::Ipc { .. }));
    }

    #[test]
    fn rejects_unknown_json_fields_and_oversized_files() {
        let directory = tempdir().expect("tempdir");
        let root = std::fs::canonicalize(directory.path()).expect("canonical root");
        let token = "0123456789abcdef0123456789abcdef";
        let unknown = root.join(format!("unis-{token}.request.json"));
        let mut file = std::fs::File::create(&unknown).expect("file");
        file.write_all(
            br#"{"version":1,"app_id":"registry:hklm:64:Contoso","mode":"silent","extra":true}"#,
        )
        .expect("write");
        let error =
            read_elevation_request_in(&root, &unknown).expect_err("unknown field must fail");
        assert!(matches!(error, PlatformError::Ipc { .. }));

        let oversized = root.join("unis-0123456789abcdef0123456789abcde0.request.json");
        let mut file = std::fs::File::create(&oversized).expect("file");
        file.write_all(&vec![b' '; MAX_IPC_FILE_BYTES as usize + 1])
            .expect("write");
        let error =
            read_elevation_request_in(&root, &oversized).expect_err("oversized file must fail");
        assert!(matches!(error, PlatformError::Ipc { .. }));
    }

    #[test]
    fn response_file_is_create_new_and_validated() {
        let directory = tempdir().expect("tempdir");
        let request =
            ElevationRequest::uninstall("registry:hklm:64:Contoso", UninstallMode::Silent);
        let pending =
            create_elevation_request_in(directory.path(), &request).expect("request file");

        write_elevation_response(&pending.result_path, &ElevationResponse::exited(0))
            .expect("first write");
        let second = write_elevation_response(&pending.result_path, &ElevationResponse::exited(0));
        assert!(matches!(second, Err(PlatformError::Ipc { .. })));
        assert_eq!(
            read_elevation_response(&pending.result_path).expect("response"),
            ElevationResponse::exited(0)
        );

        let invalid = directory
            .path()
            .join("unis-0123456789abcdef0123456789abcdef.result.json");
        let invalid_response = ElevationResponse {
            exit_code: Some(0),
            launch_error_code: Some(2),
        };
        assert!(matches!(
            write_elevation_response(&invalid, &invalid_response),
            Err(PlatformError::Ipc { .. })
        ));
    }
}
