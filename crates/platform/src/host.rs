//! Windows desktop host helpers (console attachment for dual GUI/CLI binary).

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
