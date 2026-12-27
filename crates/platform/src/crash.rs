//! Panic hook and Windows SEH unhandled-exception recorder.
//!
//! Flushes buffered diagnostic logs and writes a minimal, scrubbed crash record to
//! `%LOCALAPPDATA%\unis\logs\crash.log` before process termination.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Once;

use unis_core::{ScrubContext, build_info, scrub_sensitive_text};

use crate::logging::{default_log_dir, flush_logs, log_message};
use crate::time::unix_now;

static INSTALL_ONCE: Once = Once::new();

/// Install the panic hook and Windows SEH exception filter once per process.
pub fn install_crash_handlers() {
    INSTALL_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "unknown".to_string());
            record_crash_summary("PANIC", &format!("{location}: {payload}"));
            prev(info);
        }));

        #[cfg(windows)]
        windows_seh::install_seh_filter();
    });
}

/// Write a scrubbed crash summary to `crash.log` and flush the active log buffer.
pub fn record_crash_summary(kind: &str, detail: &str) {
    let scrubbed = scrub_sensitive_text(detail, &ScrubContext::from_env());
    log_message(
        unis_core::DiagnosticLogLevel::Error,
        "crash",
        &format!("{kind}: {scrubbed}"),
    );
    flush_logs();

    if let Some(dir) = default_log_dir() {
        let _ = fs::create_dir_all(&dir);
        let crash_path: PathBuf = dir.join("crash.log");
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_path)
        {
            let _ = writeln!(
                file,
                "[{}] [{}] unis {} ({}) — {}",
                unix_now(),
                kind,
                build_info::display_version(),
                build_info::ARCH,
                scrubbed
            );
            let _ = file.flush();
        }
    }
}

#[cfg(windows)]
mod windows_seh {
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };

    unsafe extern "system" fn seh_filter(exception_info: *const EXCEPTION_POINTERS) -> i32 {
        let detail = if !exception_info.is_null() {
            // SAFETY: Windows passes a valid `EXCEPTION_POINTERS` struct to our unhandled filter.
            let record_ptr = unsafe { (*exception_info).ExceptionRecord };
            if !record_ptr.is_null() {
                // SAFETY: `ExceptionRecord` is valid for the duration of the exception filter.
                let record = unsafe { &*record_ptr };
                format!(
                    "SEH code=0x{:08X} addr=0x{:X}",
                    record.ExceptionCode.0 as u32, record.ExceptionAddress as usize
                )
            } else {
                "SEH exception (null record)".to_string()
            }
        } else {
            "SEH exception (null pointers)".to_string()
        };
        super::record_crash_summary("SEH", &detail);
        EXCEPTION_CONTINUE_SEARCH
    }

    pub(super) fn install_seh_filter() {
        // SAFETY: Registering a valid extern "system" unhandled exception filter function.
        unsafe {
            SetUnhandledExceptionFilter(Some(seh_filter));
        }
    }
}
