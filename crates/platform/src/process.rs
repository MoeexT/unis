//! Spawn and observe uninstaller processes without shell command expansion.

use std::path::PathBuf;
use std::time::Duration;

use crate::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ProcessSpec {
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutDecision {
    ContinueWaiting,
    Terminate,
    StopWaiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessRunOutcome {
    Exited { exit_code: u32 },
    TimedOut,
    TerminatedAfterTimeout,
    StoppedWaiting,
}

pub trait ProcessObserver {
    fn on_started(&mut self, _pid: u32) {}

    /// Polled while waiting; returning true stops waiting without terminating the process.
    fn should_stop_waiting(&mut self) -> bool {
        false
    }

    fn on_timeout(&mut self, _pid: u32, _timeout: Duration) -> TimeoutDecision {
        TimeoutDecision::StopWaiting
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopProcessObserver;

impl ProcessObserver for NoopProcessObserver {}

pub trait ProcessRunner {
    fn run(
        &self,
        spec: &ProcessSpec,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ProcessRunOutcome, PlatformError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsProcessRunner;

impl ProcessRunner for WindowsProcessRunner {
    fn run(
        &self,
        spec: &ProcessSpec,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ProcessRunOutcome, PlatformError> {
        platform_run(spec, timeout, observer)
    }
}

#[cfg(not(windows))]
fn platform_run(
    _spec: &ProcessSpec,
    _timeout: Option<Duration>,
    _observer: &mut dyn ProcessObserver,
) -> Result<ProcessRunOutcome, PlatformError> {
    Err(PlatformError::Unsupported)
}

#[cfg(windows)]
fn platform_run(
    spec: &ProcessSpec,
    timeout: Option<Duration>,
    observer: &mut dyn ProcessObserver,
) -> Result<ProcessRunOutcome, PlatformError> {
    windows_process::run(spec, timeout, observer)
}

#[cfg(windows)]
pub(crate) mod windows_process {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, GetProcessId, INFINITE,
        PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    };
    use windows::core::PCWSTR;

    use super::{ProcessObserver, ProcessRunOutcome, ProcessSpec, TimeoutDecision};
    use crate::{PlatformError, windows_error_code};

    pub(crate) struct OwnedHandle(pub(crate) HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: the handle was returned by a successful Win32 call and is
            // not used again after this drop.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub(crate) enum WaitOutcome {
        Exited(u32),
        TimedOut,
        TerminatedAfterTimeout,
        StoppedWaiting,
    }

    pub(crate) fn run(
        spec: &ProcessSpec,
        timeout: Option<Duration>,
        observer: &mut dyn ProcessObserver,
    ) -> Result<ProcessRunOutcome, PlatformError> {
        let program = resolve_program(&spec.program)?;
        let program = program.to_string_lossy();
        let command_line = build_command_line(&program, &spec.args);

        let mut application = wide(OsStr::new(program.as_ref()));
        let mut command_line = wide(OsStr::new(command_line.as_str()));
        let current_directory = Path::new(program.as_ref())
            .parent()
            .map(|path| wide(path.as_os_str()));
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..STARTUPINFOW::default()
        };
        let mut process_info = PROCESS_INFORMATION::default();

        // SAFETY: all strings are NUL-terminated and remain alive for the call;
        // the output structure is valid for writes.
        let created = unsafe {
            CreateProcessW(
                PCWSTR(application.as_mut_ptr()),
                Some(windows::core::PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_SUSPENDED,
                None,
                current_directory
                    .as_ref()
                    .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
                &startup,
                &mut process_info,
            )
        };
        if let Err(error) = created {
            let code = windows_error_code(&error);
            return if code == 740 {
                Err(PlatformError::ElevationRequired)
            } else {
                Err(PlatformError::ProcessLaunch { code })
            };
        }

        let process = OwnedHandle(process_info.hProcess);
        let thread = OwnedHandle(process_info.hThread);
        let mut job = create_job();
        if let Some(job_handle) = &job {
            // SAFETY: both handles are valid and the process is still suspended.
            if unsafe { AssignProcessToJobObject(job_handle.0, process.0) }.is_err() {
                job = None;
            }
        }

        // SAFETY: the thread handle came from CreateProcessW and is still valid.
        let resumed = unsafe { ResumeThread(thread.0) };
        if resumed == u32::MAX {
            // SAFETY: GetLastError only reads thread-local error state.
            let code = unsafe { GetLastError().0 };
            let _ = terminate(process.0, job.as_ref().map(|handle| handle.0));
            return Err(PlatformError::ProcessLaunch { code });
        }

        // SAFETY: the process handle came from a successful CreateProcessW call.
        let pid = unsafe { GetProcessId(process.0) };
        observer.on_started(pid);

        match wait_for_process(
            process.0,
            job.as_ref().map(|handle| handle.0),
            timeout,
            pid,
            observer,
        )? {
            WaitOutcome::Exited(code) => Ok(ProcessRunOutcome::Exited { exit_code: code }),
            WaitOutcome::TimedOut => Ok(ProcessRunOutcome::TimedOut),
            WaitOutcome::TerminatedAfterTimeout => Ok(ProcessRunOutcome::TerminatedAfterTimeout),
            WaitOutcome::StoppedWaiting => Ok(ProcessRunOutcome::StoppedWaiting),
        }
    }

    pub(crate) fn wait_for_process(
        process: HANDLE,
        job: Option<HANDLE>,
        timeout: Option<Duration>,
        pid: u32,
        observer: &mut dyn ProcessObserver,
    ) -> Result<WaitOutcome, PlatformError> {
        const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(100);
        let mut deadline = timeout.map(|duration| Instant::now() + duration);
        loop {
            if observer.should_stop_waiting() {
                return Ok(WaitOutcome::StoppedWaiting);
            }
            let slice = match deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    remaining.min(CANCEL_POLL_INTERVAL)
                }
                None => CANCEL_POLL_INTERVAL,
            };
            let wait_millis = duration_to_millis(slice).max(1);
            // SAFETY: the process handle is valid for the duration of this call.
            let wait = unsafe { WaitForSingleObject(process, wait_millis) };
            if wait == WAIT_OBJECT_0 {
                return exit_code(process).map(WaitOutcome::Exited);
            }
            if wait != WAIT_TIMEOUT {
                // SAFETY: GetLastError only reads thread-local error state.
                let code = unsafe { GetLastError().0 };
                return Err(PlatformError::ProcessWait { code });
            }

            let Some(deadline_at) = deadline else {
                continue;
            };
            if Instant::now() < deadline_at {
                continue;
            }
            let after = timeout.expect("only finite waits can time out");
            match observer.on_timeout(pid, after) {
                TimeoutDecision::ContinueWaiting => {
                    deadline = Some(Instant::now() + after);
                }
                TimeoutDecision::Terminate => {
                    terminate(process, job)?;
                    // SAFETY: termination was requested on this valid handle.
                    let wait = unsafe { WaitForSingleObject(process, INFINITE) };
                    return if wait == WAIT_OBJECT_0 {
                        Ok(WaitOutcome::TerminatedAfterTimeout)
                    } else if wait == WAIT_FAILED {
                        // SAFETY: GetLastError only reads thread-local error state.
                        let code = unsafe { GetLastError().0 };
                        Err(PlatformError::ProcessWait { code })
                    } else {
                        Err(PlatformError::ProcessWait { code: 0 })
                    };
                }
                TimeoutDecision::StopWaiting => return Ok(WaitOutcome::TimedOut),
            }
        }
    }

    pub(crate) fn exit_code(process: HANDLE) -> Result<u32, PlatformError> {
        let mut code = 0u32;
        // SAFETY: `process` is valid and `code` is a valid out pointer.
        let result = unsafe { GetExitCodeProcess(process, &mut code) };
        result.map_err(|error| PlatformError::ProcessWait {
            code: windows_error_code(&error),
        })?;
        Ok(code)
    }

    pub(crate) fn terminate(process: HANDLE, job: Option<HANDLE>) -> Result<(), PlatformError> {
        let result = if let Some(job) = job {
            // SAFETY: the job handle is valid and owns the target process tree.
            unsafe { TerminateJobObject(job, 1) }
        } else {
            return terminate_process_only(process);
        };
        result.map_err(|error| PlatformError::ProcessTerminate {
            code: windows_error_code(&error),
        })
    }

    pub(crate) fn terminate_process_only(process: HANDLE) -> Result<(), PlatformError> {
        // SAFETY: the process handle is valid and refers to the target process.
        let result = unsafe { TerminateProcess(process, 1) };
        result.map_err(|error| PlatformError::ProcessTerminate {
            code: windows_error_code(&error),
        })
    }

    pub(crate) fn wait_until_exit(process: HANDLE) -> Result<(), PlatformError> {
        // SAFETY: the process handle is valid for the duration of this call.
        let wait = unsafe { WaitForSingleObject(process, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            Ok(())
        } else {
            // SAFETY: GetLastError only reads thread-local error state.
            let code = unsafe { GetLastError().0 };
            Err(PlatformError::ProcessWait { code })
        }
    }

    pub(crate) fn create_job() -> Option<OwnedHandle> {
        // SAFETY: a null name creates an unnamed job with default attributes.
        unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .ok()
            .map(OwnedHandle)
    }

    fn duration_to_millis(duration: Duration) -> u32 {
        duration
            .as_millis()
            .min(u128::from(INFINITE - 1))
            .try_into()
            .unwrap_or(INFINITE - 1)
    }

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn resolve_program(program: &Path) -> Result<PathBuf, PlatformError> {
        let is_bare_msiexec = program
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("msiexec.exe"))
            && program
                .parent()
                .is_none_or(|parent| parent.as_os_str().is_empty());
        if is_bare_msiexec {
            return msiexec_executable();
        }
        if !program.is_absolute() {
            return Err(PlatformError::InvalidProgram);
        }
        Ok(program.to_path_buf())
    }

    pub(super) fn msiexec_executable() -> Result<PathBuf, PlatformError> {
        let mut buffer = vec![0u16; 260];
        loop {
            // SAFETY: the buffer is writable and its full length is passed to Win32.
            let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
            if length == 0 {
                return Err(PlatformError::ProcessLaunch { code: 0 });
            }
            if length < buffer.len() {
                let mut directory = String::from_utf16_lossy(&buffer[..length]);
                directory.push_str(r"\msiexec.exe");
                return Ok(PathBuf::from(directory));
            }
            buffer.resize(length + 1, 0);
        }
    }

    pub(crate) fn quote_argument(argument: &str) -> String {
        if !argument.is_empty()
            && !argument
                .chars()
                .any(|character| matches!(character, ' ' | '\t' | '"'))
        {
            return argument.to_string();
        }

        let mut quoted = String::from("\"");
        let mut backslashes = 0usize;
        for character in argument.chars() {
            if character == '\\' {
                backslashes += 1;
            } else if character == '"' {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            } else {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
        quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
        quoted.push('"');
        quoted
    }

    fn build_command_line(program: &str, args: &[String]) -> String {
        let mut command = quote_argument(program);
        for argument in args {
            command.push(' ');
            command.push_str(&quote_argument(argument));
        }
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct RecordingObserver {
        started: Vec<u32>,
        decisions: Vec<TimeoutDecision>,
    }

    impl ProcessObserver for RecordingObserver {
        fn on_started(&mut self, pid: u32) {
            self.started.push(pid);
        }

        fn on_timeout(&mut self, _pid: u32, _timeout: Duration) -> TimeoutDecision {
            self.decisions.remove(0)
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_runner_is_unsupported() {
        let mut observer = NoopProcessObserver;
        assert_eq!(
            WindowsProcessRunner.run(
                &ProcessSpec::new("uninstall.exe", vec![]),
                None,
                &mut observer
            ),
            Err(PlatformError::Unsupported)
        );
    }

    #[cfg(windows)]
    #[test]
    fn quotes_program_and_arguments_for_create_process() {
        use super::windows_process::quote_argument;

        assert_eq!(quote_argument("plain"), "plain");
        assert_eq!(
            quote_argument(r"C:\Program Files\Contoso\uninstall.exe"),
            r#""C:\Program Files\Contoso\uninstall.exe""#
        );
        assert_eq!(
            quote_argument(r"C:\Program Files\Contoso\"),
            r#""C:\Program Files\Contoso\\""#
        );
        assert_eq!(quote_argument(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_argument(""), r#""""#);
    }

    #[cfg(windows)]
    #[test]
    fn wait_loop_stops_within_poll_interval_when_cancelled() {
        use std::time::Instant;

        use windows::Win32::System::Threading::GetCurrentProcess;

        use super::windows_process::{WaitOutcome, wait_for_process};

        struct CancelAfterFirstPoll {
            polls: usize,
        }

        impl ProcessObserver for CancelAfterFirstPoll {
            fn should_stop_waiting(&mut self) -> bool {
                self.polls += 1;
                self.polls > 1
            }
        }

        // SAFETY: GetCurrentProcess returns a valid pseudo-handle for this process.
        let current = unsafe { GetCurrentProcess() };
        let mut observer = CancelAfterFirstPoll { polls: 0 };
        let started = Instant::now();
        let outcome = wait_for_process(
            current,
            None,
            Some(Duration::from_secs(30)),
            0,
            &mut observer,
        )
        .expect("wait");

        assert!(matches!(outcome, WaitOutcome::StoppedWaiting));
        assert_eq!(observer.polls, 2);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn recording_observer_can_continue_after_timeout() {
        let mut observer = RecordingObserver {
            started: vec![],
            decisions: vec![TimeoutDecision::ContinueWaiting],
        };
        observer.on_started(7);
        assert_eq!(
            observer.on_timeout(7, Duration::from_secs(1)),
            TimeoutDecision::ContinueWaiting
        );
        assert_eq!(observer.started, vec![7]);
    }
}
