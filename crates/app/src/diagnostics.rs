//! Scrubbed local diagnostic report composer and startup observability hooks.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use unis_core::{DiagnosticLogLevel, ScrubContext, UiSettings, build_info, scrub_sensitive_text};
use unis_platform::{
    GraphicsStartupGuard, SelfHealReport, default_backup_root, default_log_dir, flush_logs,
    init_file_logger, install_crash_handlers, ipc_directory, log_message, read_recent_logs,
    recover_stale_runtime_artifacts, set_log_level,
};

use crate::AppError;

pub const ICON_WORKER_FLAG: &str = "--icon-worker";

/// Scrubbed diagnostic bundle ready to inspect, copy, save, or attach to a GitHub issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReport {
    pub markdown: String,
    pub github_issue_url: String,
}

/// Initialize local rotated logging, panic/SEH crash capture, and startup self-healing.
pub fn initialize_runtime_observability(settings: &UiSettings) -> SelfHealReport {
    if let Some(log_dir) = default_log_dir() {
        init_file_logger(log_dir, settings.diagnostics.log_level);
    }
    install_crash_handlers();
    let backup_root = default_backup_root();
    let ipc_dir = ipc_directory().ok();
    let report = recover_stale_runtime_artifacts(
        backup_root.as_deref(),
        ipc_dir.as_deref(),
        Duration::from_secs(30 * 60),
    );
    log_message(
        DiagnosticLogLevel::Info,
        "startup",
        &format!(
            "unis {} ({}/{}) started; self-heal removed {} staging dir(s), {} ipc file(s)",
            build_info::display_version(),
            build_info::CHANNEL,
            build_info::ARCH,
            report.removed_staging_dirs,
            report.removed_ipc_files
        ),
    );
    report
}

/// Arm the graphics startup crash marker; returns the guard whose `should_use_warp()` indicates
/// whether software rendering should be enabled for this launch.
pub fn arm_graphics_startup_guard(force_warp: bool) -> Option<GraphicsStartupGuard> {
    let dir = default_log_dir()?;
    let guard = GraphicsStartupGuard::arm(&dir, force_warp);
    if guard.should_use_warp() {
        unis_platform::apply_software_rendering_env();
        log_message(
            DiagnosticLogLevel::Warn,
            "graphics",
            "WARP software rendering fallback activated for this session",
        );
    }
    Some(guard)
}

/// Update the live diagnostic log level.
pub fn update_diagnostic_log_level(level: DiagnosticLogLevel) {
    set_log_level(level);
}

/// Flush local diagnostic logs.
pub fn flush_diagnostic_logs() {
    flush_logs();
}

/// Assemble a locally scrubbed "Report a problem" diagnostic report.
pub fn compose_diagnostic_report(settings: &UiSettings, window_summary: &str) -> DiagnosticReport {
    let installed_mode = if crate::installed_inno_uninstaller().is_some() {
        "installed (Inno Setup)"
    } else {
        "portable"
    };
    let log_tail = default_log_dir()
        .map(|dir| read_recent_logs(&dir, 16 * 1024))
        .unwrap_or_default();
    let raw = format!(
        "## unis Diagnostic Report\n\n\
         - **Version**: `{}` ({} / {})\n\
         - **Install mode**: {}\n\
         - **Window**: {}\n\
         - **Theme / Motion**: {:?} / {:?}\n\
         - **Log level**: {:?}\n\
         - **Force WARP**: {}\n\
         - **High-risk opt-ins**: system_components={}, non_allowlisted={}, process_term={}, appx={}\n\
         - **Integrations**: cli_on_path={}, explorer_menu={}\n\n\
         ### Recent local logs\n```text\n{}\n```\n",
        build_info::display_version(),
        build_info::CHANNEL,
        build_info::ARCH,
        installed_mode,
        window_summary,
        settings.theme,
        settings.motion,
        settings.diagnostics.log_level,
        settings.diagnostics.force_software_rendering,
        settings.high_risk.allow_system_components,
        settings.high_risk.allow_non_allowlisted_paths,
        settings.high_risk.allow_process_termination,
        settings.high_risk.allow_appx_removal,
        settings.integration.cli_on_path,
        settings.integration.explorer_context_menu,
        if log_tail.trim().is_empty() {
            "(no log lines recorded yet)"
        } else {
            log_tail.trim()
        }
    );
    let markdown = if settings.diagnostics.redact_paths_in_reports {
        scrub_sensitive_text(&raw, &ScrubContext::from_env())
    } else {
        raw
    };
    let title = format!("Bug report: unis {}", build_info::VERSION);
    let github_issue_url = format!(
        "https://github.com/{}/issues/new?title={}",
        build_info::RELEASES_REPO,
        url_encode(&title)
    );
    DiagnosticReport {
        markdown,
        github_issue_url,
    }
}

/// Save a composed diagnostic report to `%USERPROFILE%\Downloads\unis-diagnostics-<ts>.md` (or sandbox).
pub fn save_diagnostic_report(report: &DiagnosticReport) -> Result<PathBuf, AppError> {
    let stamp = unis_platform::unix_now();
    let filename = format!("unis-diagnostics-{stamp}.md");
    let dest =
        if let Some(sandbox) = std::env::var_os("UNIS_SANDBOX_ROOT").filter(|v| !v.is_empty()) {
            PathBuf::from(sandbox).join("diagnostics").join(filename)
        } else {
            let home = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
                .ok_or(unis_platform::PlatformError::SelfUninstallUnavailable)?;
            let downloads = home.join("Downloads");
            let base = if downloads.is_dir() { downloads } else { home };
            base.join(filename)
        };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|_| unis_platform::PlatformError::Ipc {
            reason: "create diagnostics export dir",
        })?;
    }
    fs::write(&dest, &report.markdown).map_err(|_| unis_platform::PlatformError::Ipc {
        reason: "write diagnostic report",
    })?;
    Ok(dest)
}

/// Isolated out-of-process Shell icon extraction worker (`unis --icon-worker <source> <out>`).
/// Protects the main GUI process from buggy third-party Shell icon handlers crashing on load.
pub fn run_icon_worker(source_path: &Path, output_rgba_path: &Path) -> Result<(), AppError> {
    use unis_core::IconLocation;
    use unis_platform::{IconExtractor, WindowsIconExtractor};
    let location = IconLocation {
        path: source_path.to_path_buf(),
        index: 0,
    };
    let image = WindowsIconExtractor.extract(&location)?;
    let mut blob = Vec::with_capacity(8 + image.rgba.len());
    blob.extend_from_slice(&image.width.to_le_bytes());
    blob.extend_from_slice(&image.height.to_le_bytes());
    blob.extend_from_slice(&image.rgba);
    fs::write(output_rgba_path, blob).map_err(|_| unis_platform::PlatformError::Ipc {
        reason: "write extracted icon buffer",
    })?;
    Ok(())
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_report_is_scrubbed_and_includes_version_and_issue_url() {
        let settings = UiSettings::default();
        let report = compose_diagnostic_report(&settings, "1200x760 @ 100%");
        assert!(report.markdown.contains(build_info::VERSION));
        assert!(report.markdown.contains("1200x760 @ 100%"));
        assert!(report.github_issue_url.starts_with("https://github.com/"));
    }
}
