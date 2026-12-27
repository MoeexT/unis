//! Windows desktop host helpers: console attachment, single-instance lock,
//! window activation, and Inno Setup RedirectionGuard handling.

const SINGLE_INSTANCE_MUTEX_PREFIX: &str = "Local\\unis-single-instance-v1";
const REDIRECTION_GUARD_HANDLED_ENV: &str = "UNIS_REDIRECTION_GUARD_HANDLED";

/// Result of attempting to acquire the GUI single-instance lock.
#[derive(Debug)]
pub enum SingleInstanceOutcome {
    /// This process owns the single-instance lock for its lifetime.
    Primary(InstanceGuard),
    /// Another GUI instance is already running; `activated` reports whether its
    /// main window was brought forward.
    AlreadyRunning { activated: bool },
}

/// RAII handle keeping the named Windows mutex alive while the GUI runs.
#[derive(Debug)]
pub struct InstanceGuard {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
    #[cfg(not(windows))]
    _private: (),
}

// SAFETY: A Win32 mutex handle can be held and closed on any thread once created
// as non-initially-owned (`bInitialOwner = false`).
unsafe impl Send for InstanceGuard {}
// SAFETY: `InstanceGuard` exposes no interior mutability after creation.
unsafe impl Sync for InstanceGuard {}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` was returned by `CreateMutexW` and is closed once.
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

/// Build the per-session (and per-sandbox) mutex name.
pub fn single_instance_mutex_name(sandbox_root: Option<&str>) -> String {
    match sandbox_root
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(root) => {
            let hash = unis_core::sha256_hex(root.to_ascii_lowercase().as_bytes());
            format!("{SINGLE_INSTANCE_MUTEX_PREFIX}-{}", &hash[..16])
        }
        None => SINGLE_INSTANCE_MUTEX_PREFIX.to_string(),
    }
}

/// Acquire the GUI single-instance lock; if another instance already holds it,
/// bring its main window to the foreground.
pub fn acquire_single_instance() -> SingleInstanceOutcome {
    if std::env::var_os("UNIS_ALLOW_MULTIPLE_INSTANCES").is_some() {
        return SingleInstanceOutcome::Primary(dummy_guard());
    }
    let sandbox = std::env::var("UNIS_SANDBOX_ROOT").ok();
    let name = single_instance_mutex_name(sandbox.as_deref());
    acquire_named_single_instance(&name, true)
}

/// Acquire a named single-instance lock (used by production code and tests).
pub fn acquire_named_single_instance(
    mutex_name: &str,
    activate_existing: bool,
) -> SingleInstanceOutcome {
    #[cfg(windows)]
    {
        windows_impl::acquire_named_single_instance(mutex_name, activate_existing)
    }
    #[cfg(not(windows))]
    {
        let _ = (mutex_name, activate_existing);
        SingleInstanceOutcome::Primary(dummy_guard())
    }
}

fn dummy_guard() -> InstanceGuard {
    #[cfg(windows)]
    {
        InstanceGuard {
            handle: windows::Win32::Foundation::HANDLE::default(),
        }
    }
    #[cfg(not(windows))]
    {
        InstanceGuard { _private: () }
    }
}

/// Attach to the parent process's console when a GUI-subsystem binary is invoked
/// with command-line arguments from an interactive terminal.
///
/// If stdout/stderr are already redirected to a pipe or file (for example by
/// scripts or `unis.com`), Windows preserves those inherited handles.
#[cfg(windows)]
pub fn attach_parent_console() -> bool {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // SAFETY: `AttachConsole(ATTACH_PARENT_PROCESS)` is a thread-safe Win32 call
    // with no pointers or borrowed memory; failure simply means there is no parent
    // console (e.g. Explorer launch) and is safely ignored.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).is_ok() }
}

/// No-op on non-Windows targets.
#[cfg(not(windows))]
pub fn attach_parent_console() -> bool {
    false
}

/// Return true if Windows RedirectionGuard mitigation is enforced on the
/// current process (for example when launched directly from an Inno Setup
/// 6.7+ per-user installer).
pub fn has_redirection_guard() -> bool {
    #[cfg(windows)]
    {
        windows_impl::has_redirection_guard()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// If Inno Setup passed RedirectionGuard onto this GUI process, relaunch a
/// clean instance through the Windows shell once so user-created junctions
/// (such as Scoop shims) remain readable. Returns `true` when the caller should
/// exit because a replacement process was started.
pub fn relaunch_without_redirection_guard() -> bool {
    if std::env::var_os(REDIRECTION_GUARD_HANDLED_ENV).is_some()
        || std::env::var_os("UNIS_SANDBOX_ROOT").is_some()
    {
        return false;
    }
    if !has_redirection_guard() {
        return false;
    }
    #[cfg(windows)]
    {
        windows_impl::relaunch_via_shell()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM,
    };
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetProcessMitigationPolicy, ProcessRedirectionTrustPolicy,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
    };
    use windows::core::{BOOL, PCWSTR, w};

    use super::{InstanceGuard, REDIRECTION_GUARD_HANDLED_ENV, SingleInstanceOutcome};

    pub(super) fn acquire_named_single_instance(
        mutex_name: &str,
        activate_existing: bool,
    ) -> SingleInstanceOutcome {
        let wide: Vec<u16> = mutex_name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives `CreateMutexW`. Passing
        // `bInitialOwner = false` creates a non-owned mutex whose kernel handle
        // keeps the name alive until `CloseHandle` in `Drop`.
        let created = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) };
        let Ok(handle) = created else {
            return SingleInstanceOutcome::Primary(super::dummy_guard());
        };
        // SAFETY: `GetLastError` reads thread-local Win32 status immediately
        // after `CreateMutexW`.
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            // SAFETY: `handle` is valid and must be released before exiting.
            let _ = unsafe { CloseHandle(handle) };
            let activated = if activate_existing {
                activate_existing_unis_window()
            } else {
                false
            };
            SingleInstanceOutcome::AlreadyRunning { activated }
        } else {
            SingleInstanceOutcome::Primary(InstanceGuard { handle })
        }
    }

    pub(super) fn has_redirection_guard() -> bool {
        // Win32 `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY` is a single 32-bit
        // flags bitfield whose bit 0 is `EnforceRedirectionTrust`.
        let mut flags: u32 = 0;
        // SAFETY: `flags` is a stack-allocated 32-bit buffer matching the Win32
        // `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY` ABI for
        // `ProcessRedirectionTrustPolicy`.
        let ok = unsafe {
            GetProcessMitigationPolicy(
                GetCurrentProcess(),
                ProcessRedirectionTrustPolicy,
                (&raw mut flags).cast::<c_void>(),
                size_of::<u32>(),
            )
            .is_ok()
        };
        ok && (flags & 0x1) != 0
    }

    pub(super) fn relaunch_via_shell() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        // Prevent infinite relaunch loops if OS policy enforces RedirectionGuard globally.
        // SAFETY: called once on process startup before spawning background threads.
        unsafe {
            std::env::set_var(REDIRECTION_GUARD_HANDLED_ENV, "1");
        }
        let wide_exe: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide_exe` is NUL-terminated and outlives `ShellExecuteW`.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide_exe.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        (result.0 as isize) > 32
    }

    struct SearchState {
        current_pid: u32,
        found: Option<HWND>,
    }

    fn activate_existing_unis_window() -> bool {
        let mut state = SearchState {
            current_pid: std::process::id(),
            found: None,
        };
        // SAFETY: `state` lives on the stack for the synchronous `EnumWindows`
        // callback and is only mutated from that callback on this thread.
        let _ = unsafe {
            EnumWindows(
                Some(enum_window_callback),
                LPARAM((&raw mut state) as isize),
            )
        };
        let Some(hwnd) = state.found else {
            return false;
        };
        // SAFETY: `hwnd` was discovered by `EnumWindows` for an existing unis window.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd).as_bool()
        }
    }

    unsafe extern "system" fn enum_window_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the live `SearchState` passed by `activate_existing_unis_window`.
        let state = unsafe { &mut *(lparam.0 as *mut SearchState) };
        // SAFETY: Win32 handle queries on `hwnd` do not dereference Rust memory.
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        if !visible {
            return BOOL(1);
        }
        let mut pid = 0u32;
        // SAFETY: `pid` is a valid stack pointer.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        }
        if pid == 0 || pid == state.current_pid {
            return BOOL(1);
        }
        // SAFETY: `GetWindowTextLengthW` takes only `hwnd`.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 || len > 128 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        // SAFETY: `buf` has capacity `len + 1`.
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize]);
        if title == "unis" {
            state.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutex_name_scopes_to_sandbox_case_insensitively() {
        let default_name = single_instance_mutex_name(None);
        let a = single_instance_mutex_name(Some(r"C:\Sandbox\One"));
        let b = single_instance_mutex_name(Some(r"c:\sandbox\one"));
        let c = single_instance_mutex_name(Some(r"C:\Sandbox\Two"));
        assert_ne!(default_name, a);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[cfg(windows)]
    #[test]
    fn named_single_instance_blocks_second_holder_until_dropped() {
        let name = format!(
            "Local\\unis-test-single-instance-{}-{}",
            std::process::id(),
            crate::time::unix_now()
        );
        let first = acquire_named_single_instance(&name, false);
        assert!(matches!(first, SingleInstanceOutcome::Primary(_)));

        let second = acquire_named_single_instance(&name, false);
        assert!(matches!(
            second,
            SingleInstanceOutcome::AlreadyRunning { activated: false }
        ));

        drop(first);

        let third = acquire_named_single_instance(&name, false);
        assert!(matches!(third, SingleInstanceOutcome::Primary(_)));
    }
}
