//! Bounded, size-rotated, redacted local file logger in `%LOCALAPPDATA%\unis\logs\`.
//!
//! Honors [`DiagnosticLogLevel`], scrubs usernames/computer names/user profile paths
//! before writing to disk, rotates at 512 KiB (keeping 3 generations), and supports
//! closing the file handle cleanly before self-uninstall.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use unis_core::{DiagnosticLogLevel, ScrubContext, scrub_sensitive_text};

use crate::time::unix_now;

/// Maximum bytes in `unis.log` before rotating to `.1` / `.2`.
pub const MAX_LOG_FILE_BYTES: u64 = 512 * 1024;
const MAX_ROTATED_FILES: usize = 3;

struct LoggerState {
    dir: PathBuf,
    level: DiagnosticLogLevel,
    scrub: ScrubContext,
    writer: Option<BufWriter<File>>,
    bytes_written: u64,
}

static GLOBAL_LOGGER: Mutex<Option<LoggerState>> = Mutex::new(None);

fn level_rank(level: DiagnosticLogLevel) -> u8 {
    match level {
        DiagnosticLogLevel::Error => 0,
        DiagnosticLogLevel::Warn => 1,
        DiagnosticLogLevel::Info => 2,
        DiagnosticLogLevel::Debug => 3,
    }
}

fn level_tag(level: DiagnosticLogLevel) -> &'static str {
    match level {
        DiagnosticLogLevel::Error => "ERROR",
        DiagnosticLogLevel::Warn => "WARN",
        DiagnosticLogLevel::Info => "INFO",
        DiagnosticLogLevel::Debug => "DEBUG",
    }
}

/// Resolve the default per-user log directory (`UNIS_SANDBOX_ROOT\logs` or `%LOCALAPPDATA%\unis\logs`).
pub fn default_log_dir() -> Option<PathBuf> {
    if let Some(sandbox) = std::env::var_os("UNIS_SANDBOX_ROOT").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(sandbox).join("logs"));
    }
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("unis").join("logs"))
}

/// Initialize (or reconfigure) the bounded global file logger.
pub fn init_file_logger(dir: PathBuf, level: DiagnosticLogLevel) {
    let mut guard = GLOBAL_LOGGER.lock();
    let _ = fs::create_dir_all(&dir);
    let log_path = dir.join("unis.log");
    let existing_len = fs::metadata(&log_path).map_or(0, |m| m.len());
    let writer = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()
        .map(BufWriter::new);
    *guard = Some(LoggerState {
        dir,
        level,
        scrub: ScrubContext::from_env(),
        writer,
        bytes_written: existing_len,
    });
}

/// Update the active log level without reopening the file.
pub fn set_log_level(level: DiagnosticLogLevel) {
    if let Some(state) = GLOBAL_LOGGER.lock().as_mut() {
        state.level = level;
    }
}

/// Append a redacted line to the active rotated log file if `level` passes the configured threshold.
pub fn log_message(level: DiagnosticLogLevel, target: &str, message: &str) {
    let mut guard = GLOBAL_LOGGER.lock();
    let Some(state) = guard.as_mut() else {
        return;
    };
    if level_rank(level) > level_rank(state.level) {
        return;
    }
    let scrubbed = scrub_sensitive_text(message, &state.scrub);
    let line = format!(
        "[{}] [{}] [{}] {}\n",
        unix_now(),
        level_tag(level),
        target,
        scrubbed.replace('\r', " ").replace('\n', " | ")
    );
    write_line_to_state(state, &line);
}

fn write_line_to_state(state: &mut LoggerState, line: &str) {
    if state.bytes_written.saturating_add(line.len() as u64) > MAX_LOG_FILE_BYTES {
        rotate_logs(state);
    }
    if state.writer.is_none() {
        let log_path = state.dir.join("unis.log");
        state.writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok()
            .map(BufWriter::new);
    }
    if let Some(writer) = state.writer.as_mut()
        && writer.write_all(line.as_bytes()).is_ok()
    {
        state.bytes_written = state.bytes_written.saturating_add(line.len() as u64);
    }
}

fn rotate_logs(state: &mut LoggerState) {
    if let Some(mut writer) = state.writer.take() {
        let _ = writer.flush();
    }
    for idx in (1..MAX_ROTATED_FILES).rev() {
        let from = if idx == 1 {
            state.dir.join("unis.log")
        } else {
            state.dir.join(format!("unis.log.{}", idx - 1))
        };
        let to = state.dir.join(format!("unis.log.{idx}"));
        if from.exists() {
            let _ = fs::remove_file(&to);
            let _ = fs::rename(&from, &to);
        }
    }
    state.bytes_written = 0;
    let log_path = state.dir.join("unis.log");
    state.writer = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&log_path)
        .ok()
        .map(BufWriter::new);
}

/// Flush buffered log entries to disk (called on clean exit and panic/SEH crash handlers).
pub fn flush_logs() {
    if let Some(state) = GLOBAL_LOGGER.lock().as_mut()
        && let Some(writer) = state.writer.as_mut()
    {
        let _ = writer.flush();
    }
}

/// Flush and close the open log file handle so `self_uninstall` can delete `%LOCALAPPDATA%\unis\logs\`.
pub fn close_log_handle() {
    if let Some(state) = GLOBAL_LOGGER.lock().as_mut()
        && let Some(mut writer) = state.writer.take()
    {
        let _ = writer.flush();
    }
}

/// Read the tail of the current log file (up to `max_bytes`), flushing first.
pub fn read_recent_logs(dir: &Path, max_bytes: usize) -> String {
    flush_logs();
    let log_path = dir.join("unis.log");
    let Ok(bytes) = fs::read(&log_path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(max_bytes);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_scrubs_rotates_and_closes_handle_cleanly() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().to_path_buf();
        let mut state = LoggerState {
            dir: dir.clone(),
            level: DiagnosticLogLevel::Info,
            scrub: ScrubContext {
                user_profile: Some(r"C:\Users\ContosoUser".to_string()),
                username: Some("ContosoUser".to_string()),
                computer_name: Some("CONTOSO-PC".to_string()),
            },
            writer: None,
            bytes_written: 0,
        };
        let scrubbed = scrub_sensitive_text(
            r"opened C:\Users\ContosoUser\AppData on CONTOSO-PC",
            &state.scrub,
        );
        write_line_to_state(&mut state, &format!("{scrubbed}\n"));
        if let Some(w) = state.writer.as_mut() {
            w.flush().expect("flush");
        }
        let content = fs::read_to_string(dir.join("unis.log")).expect("read log");
        assert!(!content.contains("ContosoUser"));
        assert!(!content.contains("CONTOSO-PC"));

        // Force rotation when exceeding MAX_LOG_FILE_BYTES.
        state.bytes_written = MAX_LOG_FILE_BYTES;
        write_line_to_state(&mut state, "after rotation\n");
        if let Some(mut w) = state.writer.take() {
            w.flush().expect("flush");
        }
        assert!(dir.join("unis.log.1").exists());
        assert!(
            fs::read_to_string(dir.join("unis.log"))
                .expect("new log")
                .contains("after rotation")
        );
    }
}
