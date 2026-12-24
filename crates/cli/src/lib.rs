//! Command-line interface for unis.

use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::bail;
use clap::{Parser, Subcommand};
use serde::Serialize;
use unis_app::{
    AppError, LeftoverPreviewSession, LeftoverSnapshotSession, backup_selected_leftovers,
    execute_uninstall, plan_uninstall, prepare_restore, resolve_target, restore_backup,
    scan_leftovers, scan_leftovers_after_uninstall, scan_leftovers_by_target,
    try_capture_leftover_session,
};
use unis_core::{
    BackupManifest, ExitOutcome, InstalledApp, JobState, LeftoverClass, LeftoverPreview,
    LeftoverSelectionSummary, LeftoverTarget, PlannedUninstallCommand, RegistryHive,
    RegistryKeyRef, RegistryView, SnapshotDiff, UninstallMode, UninstallPlan, UninstallResult,
};
use unis_platform::{
    ElevationBroker, PlatformError, ProcessRunner, RestorePlan, RestoreReport, TimeoutDecision,
    WindowsElevationBroker, WindowsProcessRunner,
};

const DEFAULT_TIMEOUT_SECONDS: u64 = 30 * 60;
/// Exit code used when the user declines a destructive prompt.
pub const EXIT_USER_CANCELLED: u32 = 1602;
/// Exit code used when restoring would overwrite existing targets.
pub const EXIT_RESTORE_CONFLICT: u32 = 183;

#[derive(Debug, Parser)]
#[command(name = "unis", version, about = "Windows uninstall utility")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List installed applications.
    List {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Include system components and updates.
        #[arg(long)]
        all: bool,
    },
    /// Uninstall an application.
    Uninstall {
        /// Application id or exact name.
        target: String,
        /// Use the silent uninstall command.
        #[arg(long)]
        silent: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Show what would happen without changing the system.
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Seconds to wait before asking what to do.
        #[arg(long, default_value_t = DEFAULT_TIMEOUT_SECONDS, value_name = "SECONDS")]
        timeout: u64,
    },
    /// Scan for leftovers of an application.
    Scan {
        /// Application id or name.
        target: String,
        /// Also select leftover items that need review.
        #[arg(long)]
        include_review: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Show what would be cleaned without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Restore a previous cleanup from the quarantine.
    Restore {
        /// Backup identifier shown by `scan`.
        backup_id: String,
        /// Replace targets that already exist.
        #[arg(long)]
        overwrite: bool,
        /// Show what would be restored without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

trait CliBackend {
    fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError>;

    fn runner(&self) -> &dyn ProcessRunner;

    fn elevation(&self) -> &dyn ElevationBroker;

    fn capture_leftover_baseline(&self, _app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
        None
    }

    fn scan_after_uninstall(
        &self,
        _app: &InstalledApp,
        _baseline: Option<&LeftoverSnapshotSession>,
    ) -> Result<LeftoverPreviewSession, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn scan(&self, target: &str) -> Result<LeftoverPreviewSession, AppError>;

    fn clean(&self, session: &LeftoverPreviewSession) -> Result<BackupManifest, AppError>;

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, AppError>;

    fn restore(&self, backup_id: &str, overwrite_existing: bool)
    -> Result<RestoreReport, AppError>;
}

struct RealBackend {
    runner: WindowsProcessRunner,
    elevation: WindowsElevationBroker,
}

impl Default for RealBackend {
    fn default() -> Self {
        Self {
            runner: WindowsProcessRunner,
            elevation: WindowsElevationBroker,
        }
    }
}

impl CliBackend for RealBackend {
    fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
        unis_app::list_installed()
    }

    fn runner(&self) -> &dyn ProcessRunner {
        &self.runner
    }

    fn elevation(&self) -> &dyn ElevationBroker {
        &self.elevation
    }

    fn capture_leftover_baseline(&self, app: &InstalledApp) -> Option<LeftoverSnapshotSession> {
        try_capture_leftover_session(app)
    }

    fn scan_after_uninstall(
        &self,
        app: &InstalledApp,
        baseline: Option<&LeftoverSnapshotSession>,
    ) -> Result<LeftoverPreviewSession, AppError> {
        scan_leftovers_after_uninstall(app, baseline)
    }

    fn scan(&self, target: &str) -> Result<LeftoverPreviewSession, AppError> {
        let apps = unis_app::list_installed()?;
        match resolve_target(&apps, target) {
            Ok(app) => scan_leftovers(app),
            Err(AppError::TargetNotFound(_)) => scan_leftovers_by_target(target),
            Err(error) => Err(error),
        }
    }

    fn clean(&self, session: &LeftoverPreviewSession) -> Result<BackupManifest, AppError> {
        backup_selected_leftovers(session)
    }

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, AppError> {
        prepare_restore(backup_id)
    }

    fn restore(
        &self,
        backup_id: &str,
        overwrite_existing: bool,
    ) -> Result<RestoreReport, AppError> {
        restore_backup(backup_id, overwrite_existing)
    }
}

struct CliIo<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
    error: &'a mut dyn Write,
    terminal_input: bool,
}

/// Run the CLI with arguments that do not include the program name.
pub fn run(args: impl IntoIterator<Item = String>) -> anyhow::Result<u32> {
    let cli = Cli::parse_from(std::iter::once("unis".to_string()).chain(args));
    let backend = RealBackend::default();
    let terminal_input = std::io::stdin().is_terminal();
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut error = std::io::stderr().lock();
    let mut io = CliIo {
        input: &mut input,
        output: &mut output,
        error: &mut error,
        terminal_input,
    };
    run_cli(cli, &backend, &mut io)
}

fn run_cli(cli: Cli, backend: &dyn CliBackend, io: &mut CliIo<'_>) -> anyhow::Result<u32> {
    match cli.command {
        Command::List { json, all } => {
            let apps: Vec<_> = backend
                .list_installed()?
                .into_iter()
                .filter(|app| all || (!app.system_component && !app.is_update))
                .collect();
            if json {
                writeln!(io.output, "{}", serde_json::to_string_pretty(&apps)?)?;
            } else {
                for app in apps {
                    writeln!(
                        io.output,
                        "{}\t{}\t{}",
                        app.name,
                        app.version.as_deref().unwrap_or("-"),
                        app.publisher.as_deref().unwrap_or("-"),
                    )?;
                }
            }
            Ok(0)
        }
        Command::Uninstall {
            target,
            silent,
            yes,
            dry_run,
            json,
            timeout,
        } => {
            if timeout == 0 {
                bail!("timeout must be at least 1 second");
            }
            let apps = backend.list_installed()?;
            let app = resolve_target(&apps, &target)?;
            let mode = if silent {
                UninstallMode::Silent
            } else {
                UninstallMode::Interactive
            };
            let plan = plan_uninstall(app, mode)?;

            if dry_run {
                if json {
                    write_json_output(io.output, true, &plan, None, None)?;
                } else {
                    write_plan(io.output, &plan)?;
                }
                return Ok(0);
            }

            if !json {
                write_plan(io.error, &plan)?;
            }
            if !yes && !confirm(io, "Proceed with uninstall? [y/N] ")? {
                let result = UninstallResult::cancelled_before_start(&plan);
                write_result(io, json, &plan, &result, None)?;
                return Ok(exit_code_for_result(&result));
            }

            let baseline = backend.capture_leftover_baseline(app);
            let timeout = Some(Duration::from_secs(timeout));
            let result = {
                let mut observer = CliObserver { io };
                execute_uninstall(
                    &plan,
                    backend.runner(),
                    backend.elevation(),
                    timeout,
                    &mut observer,
                )?
            };
            let mut leftovers = None;
            let mut leftover_error = None;
            if matches!(
                result.outcome,
                ExitOutcome::Success | ExitOutcome::SuccessRebootRequired
            ) {
                match backend.scan_after_uninstall(app, baseline.as_ref()) {
                    Ok(session) => leftovers = Some(session),
                    Err(error) => leftover_error = Some(error.to_string()),
                }
            }
            write_result(io, json, &plan, &result, leftovers.as_ref())?;
            if !json && let Some(session) = &leftovers {
                write_uninstall_leftovers(io.output, session)?;
            }
            if let Some(error) = leftover_error {
                writeln!(io.error, "Warning: could not scan leftovers: {error}")?;
            }
            Ok(exit_code_for_result(&result))
        }
        Command::Scan {
            target,
            include_review,
            yes,
            dry_run,
            json,
        } => {
            let mut session = backend.scan(&target)?;
            if include_review {
                let review_keys: Vec<String> = session
                    .preview()
                    .items_in(LeftoverClass::NeedsReview)
                    .map(|item| item.key())
                    .collect();
                for key in review_keys {
                    session.set_selected(&key, true)?;
                }
            }
            let summary = session.summary();
            if !json {
                let output = if dry_run {
                    &mut io.output
                } else {
                    &mut io.error
                };
                write_preview(output, &session)?;
            }

            if summary.selected_count == 0 {
                if json {
                    write_scan_output(io.output, dry_run, false, &session, None)?;
                } else if dry_run {
                    writeln!(io.output, "Dry run: nothing would be cleaned.")?;
                } else if session.preview().is_empty() {
                    writeln!(io.output, "No leftovers found for {target}.")?;
                } else {
                    writeln!(
                        io.output,
                        "No leftover items selected; pass --include-review to select items that need review."
                    )?;
                }
                return Ok(0);
            }

            if dry_run {
                if json {
                    write_scan_output(io.output, true, false, &session, None)?;
                } else {
                    writeln!(io.output, "Dry run: nothing was changed.")?;
                }
                return Ok(0);
            }

            if !yes && !confirm(io, "Clean the selected leftovers? [y/N] ")? {
                if json {
                    write_scan_output(io.output, false, true, &session, None)?;
                } else {
                    writeln!(io.output, "Cleanup cancelled.")?;
                }
                return Ok(EXIT_USER_CANCELLED);
            }

            let manifest = backend.clean(&session)?;
            if json {
                write_scan_output(io.output, false, false, &session, Some(&manifest))?;
            } else {
                writeln!(
                    io.output,
                    "Cleaned {} item(s) into backup {}. Restore with: unis restore {}",
                    manifest.entries.len(),
                    manifest.id,
                    manifest.id
                )?;
            }
            Ok(0)
        }
        Command::Restore {
            backup_id,
            overwrite,
            dry_run,
            json,
        } => {
            let plan = backend.prepare_restore(&backup_id)?;
            let conflicts = plan.conflict_count();
            if dry_run {
                if json {
                    write_restore_output(io.output, true, &plan, None)?;
                } else {
                    write_restore_plan(io.output, &plan)?;
                    writeln!(io.output, "Dry run: nothing was changed.")?;
                }
                return Ok(0);
            }
            if conflicts > 0 && !overwrite {
                if json {
                    write_restore_output(io.output, false, &plan, None)?;
                } else {
                    write_restore_plan(io.output, &plan)?;
                    writeln!(
                        io.error,
                        "Restoring would overwrite {conflicts} existing target(s); pass --overwrite to replace them."
                    )?;
                }
                return Ok(EXIT_RESTORE_CONFLICT);
            }
            let report = backend.restore(&backup_id, overwrite)?;
            if json {
                write_restore_output(io.output, false, &plan, Some(&report))?;
            } else {
                writeln!(
                    io.output,
                    "Restored {} item(s) from backup {} ({} overwritten).",
                    report.restored_count, report.backup_id, report.overwritten_count
                )?;
            }
            Ok(0)
        }
    }
}

fn confirm(io: &mut CliIo<'_>, prompt: &str) -> anyhow::Result<bool> {
    if !io.terminal_input {
        bail!("confirmation required; pass --yes to skip it");
    }
    write!(io.error, "{prompt}")?;
    io.error.flush()?;
    let mut line = String::new();
    io.input.read_line(&mut line)?;
    let answer = line.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

struct CliObserver<'a, 'b> {
    io: &'a mut CliIo<'b>,
}

impl unis_app::UninstallObserver for CliObserver<'_, '_> {
    fn state_changed(&mut self, state: JobState) {
        let message = match state {
            JobState::Preparing => Some("Preparing uninstall..."),
            JobState::Elevating => Some("Requesting administrator privileges..."),
            _ => None,
        };
        if let Some(message) = message {
            let _ = writeln!(self.io.error, "{message}");
        }
    }

    fn process_started(&mut self, pid: u32) {
        let _ = writeln!(self.io.error, "Uninstaller process started (PID {pid}).");
    }

    fn on_timeout(&mut self, pid: u32, timeout: Duration) -> TimeoutDecision {
        if !self.io.terminal_input {
            return TimeoutDecision::StopWaiting;
        }
        loop {
            let _ = writeln!(
                self.io.error,
                "Uninstaller process {pid} is still running after {} seconds.",
                timeout.as_secs()
            );
            let _ = write!(
                self.io.error,
                "Choose [w] wait again, [t] terminate, or [c] continue in background: "
            );
            let _ = self.io.error.flush();
            let mut line = String::new();
            if !matches!(self.io.input.read_line(&mut line), Ok(count) if count > 0) {
                return TimeoutDecision::StopWaiting;
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "w" | "wait" => return TimeoutDecision::ContinueWaiting,
                "t" | "terminate" => return TimeoutDecision::Terminate,
                "c" | "continue" => return TimeoutDecision::StopWaiting,
                _ => {}
            }
        }
    }
}

#[derive(Serialize)]
struct UninstallOutput<'a> {
    dry_run: bool,
    plan: &'a UninstallPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a UninstallResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    leftovers: Option<UninstallLeftoversOutput<'a>>,
}

#[derive(Serialize)]
struct UninstallLeftoversOutput<'a> {
    preview: &'a LeftoverPreview,
    selection: LeftoverSelectionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<&'a SnapshotDiff>,
}

fn write_result(
    io: &mut CliIo<'_>,
    json: bool,
    plan: &UninstallPlan,
    result: &UninstallResult,
    leftovers: Option<&LeftoverPreviewSession>,
) -> anyhow::Result<()> {
    if json {
        write_json_output(io.output, false, plan, Some(result), leftovers)
    } else {
        match result.outcome {
            ExitOutcome::Success => {
                writeln!(io.output, "Uninstall completed: {}", result.app_name)?;
            }
            ExitOutcome::SuccessRebootRequired => {
                writeln!(
                    io.output,
                    "Uninstall completed: {}. Restart required (exit code {}).",
                    result.app_name,
                    result.exit_code.unwrap_or(3010)
                )?;
            }
            ExitOutcome::UserCancelled => {
                writeln!(io.output, "Uninstall cancelled: {}", result.app_name)?;
            }
            ExitOutcome::WaitCancelled => {
                if result.process_left_running {
                    writeln!(
                        io.output,
                        "Stopped waiting for the uninstaller to exit: {}. It may still be running; no changes were rolled back.",
                        result.app_name
                    )?;
                } else {
                    writeln!(
                        io.output,
                        "Stopped waiting for the uninstaller: {}.",
                        result.app_name
                    )?;
                }
            }
            ExitOutcome::TimedOut => {
                if result.process_left_running {
                    writeln!(
                        io.output,
                        "Timed out waiting for the uninstaller: {}. The process may still be running.",
                        result.app_name
                    )?;
                } else {
                    writeln!(
                        io.output,
                        "Timed out waiting for the uninstaller; termination was requested: {}",
                        result.app_name
                    )?;
                }
            }
            ExitOutcome::Failed => {
                if let Some(code) = result.exit_code {
                    writeln!(
                        io.output,
                        "Uninstall failed: {} (exit code {code}).",
                        result.app_name
                    )?;
                } else {
                    writeln!(io.output, "Uninstall failed: {}.", result.app_name)?;
                }
            }
        }
        Ok(())
    }
}

fn write_json_output(
    output: &mut dyn Write,
    dry_run: bool,
    plan: &UninstallPlan,
    result: Option<&UninstallResult>,
    leftovers: Option<&LeftoverPreviewSession>,
) -> anyhow::Result<()> {
    let value = UninstallOutput {
        dry_run,
        plan,
        result,
        leftovers: leftovers.map(|session| UninstallLeftoversOutput {
            preview: session.preview(),
            selection: session.summary(),
            diff: session.diff(),
        }),
    };
    serde_json::to_writer_pretty(&mut *output, &value)?;
    writeln!(output)?;
    Ok(())
}

fn write_uninstall_leftovers(
    output: &mut dyn Write,
    session: &LeftoverPreviewSession,
) -> anyhow::Result<()> {
    writeln!(output)?;
    if let Some(diff) = session.diff() {
        writeln!(
            output,
            "Leftovers (compared with the pre-uninstall snapshot: {} removed, {} added, {} changed):",
            diff.removed_count(),
            diff.added_count(),
            diff.changed_count()
        )?;
    } else {
        writeln!(output, "Leftovers (pre-uninstall snapshot unavailable):")?;
    }
    write_preview(output, session)?;
    if !session.preview().is_empty() {
        writeln!(
            output,
            "Nothing was cleaned automatically; review the items before cleaning."
        )?;
    }
    Ok(())
}

fn write_plan(output: &mut dyn Write, plan: &UninstallPlan) -> anyhow::Result<()> {
    writeln!(output, "Application: {}", plan.app_name)?;
    writeln!(output, "ID: {}", plan.app_id)?;
    writeln!(
        output,
        "Mode: {}",
        match plan.mode {
            UninstallMode::Interactive => "interactive",
            UninstallMode::Silent => "silent",
        }
    )?;
    writeln!(
        output,
        "Elevation: {}",
        if plan.requires_elevation {
            "required"
        } else {
            "not required"
        }
    )?;
    writeln!(output, "Command: {}", format_command(plan))?;
    Ok(())
}

#[derive(Serialize)]
struct ScanOutput<'a> {
    dry_run: bool,
    cancelled: bool,
    preview: &'a LeftoverPreview,
    selection: LeftoverSelectionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<&'a BackupManifest>,
}

fn write_scan_output(
    output: &mut dyn Write,
    dry_run: bool,
    cancelled: bool,
    session: &LeftoverPreviewSession,
    backup: Option<&BackupManifest>,
) -> anyhow::Result<()> {
    let value = ScanOutput {
        dry_run,
        cancelled,
        preview: session.preview(),
        selection: session.summary(),
        backup,
    };
    serde_json::to_writer_pretty(&mut *output, &value)?;
    writeln!(output)?;
    Ok(())
}

fn write_preview(output: &mut dyn Write, session: &LeftoverPreviewSession) -> anyhow::Result<()> {
    let preview = session.preview();
    writeln!(output, "Application: {}", preview.app_name)?;
    if preview.is_empty() {
        writeln!(output, "No leftovers found.")?;
        return Ok(());
    }
    for class in LeftoverClass::ALL {
        let items: Vec<_> = preview.items_in(class).collect();
        if items.is_empty() {
            continue;
        }
        let heading = match class {
            LeftoverClass::SafeToClean => "Safe to clean",
            LeftoverClass::NeedsReview => "Needs review",
            LeftoverClass::Protected => "Protected",
        };
        writeln!(output, "{heading} ({}):", items.len())?;
        for item in items {
            let marker = if class == LeftoverClass::Protected {
                "[-]"
            } else if session.selection().is_selected(&item.key()) {
                "[x]"
            } else {
                "[ ]"
            };
            let mut line = format!("  {marker} {}", display_target(&item.target));
            if let Some(size) = item.size_bytes {
                line.push_str(&format!(" ({})", format_bytes(size)));
            }
            line.push_str(&format!(
                " - {} / {}",
                snake_label(&item.source),
                snake_label(&item.reason)
            ));
            writeln!(output, "{line}")?;
        }
    }
    let summary = session.summary();
    writeln!(
        output,
        "Selected: {} of {} item(s), {}",
        summary.selected_count,
        preview.items.len(),
        format_bytes(summary.selected_bytes)
    )?;
    Ok(())
}

#[derive(Serialize)]
struct RestoreItemOutput<'a> {
    target: &'a LeftoverTarget,
    exists: bool,
}

#[derive(Serialize)]
struct RestorePlanOutput<'a> {
    manifest: &'a BackupManifest,
    items: Vec<RestoreItemOutput<'a>>,
}

#[derive(Serialize)]
struct RestoreResultOutput<'a> {
    backup_id: &'a str,
    restored_count: usize,
    overwritten_count: usize,
}

#[derive(Serialize)]
struct RestoreOutput<'a> {
    dry_run: bool,
    plan: RestorePlanOutput<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<RestoreResultOutput<'a>>,
}

fn write_restore_output(
    output: &mut dyn Write,
    dry_run: bool,
    plan: &RestorePlan,
    result: Option<&RestoreReport>,
) -> anyhow::Result<()> {
    let value = RestoreOutput {
        dry_run,
        plan: RestorePlanOutput {
            manifest: &plan.manifest,
            items: plan
                .items
                .iter()
                .map(|item| RestoreItemOutput {
                    target: &item.target,
                    exists: item.exists,
                })
                .collect(),
        },
        result: result.map(|report| RestoreResultOutput {
            backup_id: &report.backup_id,
            restored_count: report.restored_count,
            overwritten_count: report.overwritten_count,
        }),
    };
    serde_json::to_writer_pretty(&mut *output, &value)?;
    writeln!(output)?;
    Ok(())
}

fn write_restore_plan(output: &mut dyn Write, plan: &RestorePlan) -> anyhow::Result<()> {
    writeln!(output, "Backup: {}", plan.manifest.id)?;
    if let Some(name) = &plan.manifest.app_name {
        writeln!(output, "Application: {name}")?;
    }
    writeln!(output, "Targets ({}):", plan.items.len())?;
    for item in &plan.items {
        let status = if item.exists { "exists" } else { "new" };
        writeln!(output, "  [{status}] {}", display_target(&item.target))?;
    }
    Ok(())
}

fn display_target(target: &LeftoverTarget) -> String {
    match target {
        LeftoverTarget::FileSystem(path) => path.display().to_string(),
        LeftoverTarget::RegistryKey(key) => format!(
            "{}\\{}",
            registry_root_label(key),
            key.path.trim_matches('\\')
        ),
        LeftoverTarget::RegistryValue { key, name } => format!(
            "{}\\{} :: {}",
            registry_root_label(key),
            key.path.trim_matches('\\'),
            name
        ),
    }
}

fn registry_root_label(key: &RegistryKeyRef) -> &'static str {
    match (key.hive, key.view) {
        (RegistryHive::CurrentUser, _) => "HKCU",
        (RegistryHive::LocalMachine, RegistryView::Registry64) => "HKLM",
        (RegistryHive::LocalMachine, RegistryView::Registry32) => "HKLM(32)",
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

fn snake_label<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(label)) => label,
        _ => "unknown".to_string(),
    }
}

fn format_command(plan: &UninstallPlan) -> String {
    match &plan.command {
        PlannedUninstallCommand::Msi { product_code } => {
            let mut command = format!("msiexec.exe /x {product_code}");
            if plan.mode == UninstallMode::Silent {
                command.push_str(" /qn /norestart");
            }
            command
        }
        PlannedUninstallCommand::Exe { program, args } => {
            let mut command = display_argument(program);
            for argument in args {
                command.push(' ');
                command.push_str(&display_argument(argument));
            }
            command
        }
    }
}

fn display_argument(argument: &str) -> String {
    if argument.is_empty() {
        return "\"\"".to_string();
    }
    if argument
        .chars()
        .any(|character| matches!(character, ' ' | '\t' | '"'))
    {
        format!("\"{}\"", argument.replace('"', "\\\""))
    } else {
        argument.to_string()
    }
}

pub fn exit_code_for_result(result: &UninstallResult) -> u32 {
    match result.outcome {
        ExitOutcome::Success => 0,
        ExitOutcome::SuccessRebootRequired => result.exit_code.unwrap_or(3010),
        ExitOutcome::UserCancelled | ExitOutcome::WaitCancelled => EXIT_USER_CANCELLED,
        ExitOutcome::Failed | ExitOutcome::TimedOut => 1603,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::Cursor;
    use std::rc::Rc;

    use clap::Parser;
    use unis_app::LeftoverSnapshotSession;
    use unis_core::{
        AppSource, BackupEntry, BackupPayload, ClassifiedLeftover, ElevationRequest, ExitOutcome,
        InstallScope, LeftoverCandidate, LeftoverClass, LeftoverReason, LeftoverReport,
        LeftoverSource, OwnershipEvidence, PathFacts, RegistryHive, RegistryView, SnapshotDiff,
        SnapshotPlan, SystemLocations, UninstallSnapshot, sha256_hex,
    };
    use unis_platform::{
        ElevatedRunOutcome, PlatformError, ProcessObserver, ProcessRunOutcome, ProcessSpec,
        RestorePlanItem,
    };

    use super::*;

    fn parse(args: &[&str]) -> Cli {
        let args = std::iter::once("unis").chain(args.iter().copied());
        Cli::try_parse_from(args).expect("valid command line")
    }

    fn app(scope: InstallScope) -> InstalledApp {
        InstalledApp {
            id: match scope {
                InstallScope::Machine => "registry:hklm:64:Contoso".to_string(),
                InstallScope::CurrentUser => "registry:hkcu:64:Contoso".to_string(),
            },
            name: "Contoso App".to_string(),
            version: Some("1.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: None,
            display_icon: None,
            uninstall_string: Some(r#""C:\Program Files\Contoso\uninstall.exe""#.to_string()),
            quiet_uninstall_string: Some(
                r#""C:\Program Files\Contoso\uninstall.exe" /S"#.to_string(),
            ),
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: if scope == InstallScope::Machine {
                    RegistryHive::LocalMachine
                } else {
                    RegistryHive::CurrentUser
                },
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: scope,
            system_component: false,
            is_update: false,
        }
    }

    struct FakeRunner {
        result: Result<ProcessRunOutcome, PlatformError>,
        calls: RefCell<Vec<ProcessSpec>>,
        timeout_decisions: RefCell<Vec<TimeoutDecision>>,
    }

    impl FakeRunner {
        fn exited(code: u32) -> Self {
            Self {
                result: Ok(ProcessRunOutcome::Exited { exit_code: code }),
                calls: RefCell::new(Vec::new()),
                timeout_decisions: RefCell::new(Vec::new()),
            }
        }

        fn timed_out() -> Self {
            Self {
                result: Ok(ProcessRunOutcome::TimedOut),
                calls: RefCell::new(Vec::new()),
                timeout_decisions: RefCell::new(Vec::new()),
            }
        }
    }

    impl ProcessRunner for FakeRunner {
        fn run(
            &self,
            spec: &ProcessSpec,
            _timeout: Option<Duration>,
            observer: &mut dyn ProcessObserver,
        ) -> Result<ProcessRunOutcome, PlatformError> {
            self.calls.borrow_mut().push(spec.clone());
            observer.on_started(1234);
            if matches!(self.result, Ok(ProcessRunOutcome::TimedOut)) {
                let decision = observer.on_timeout(1234, Duration::from_secs(5));
                self.timeout_decisions.borrow_mut().push(decision);
            }
            self.result.clone()
        }
    }

    struct FakeElevation {
        result: Result<ElevatedRunOutcome, PlatformError>,
        calls: RefCell<Vec<ElevationRequest>>,
    }

    impl ElevationBroker for FakeElevation {
        fn run(
            &self,
            request: &ElevationRequest,
            _timeout: Option<Duration>,
            observer: &mut dyn ProcessObserver,
        ) -> Result<ElevatedRunOutcome, PlatformError> {
            self.calls.borrow_mut().push(request.clone());
            if self.result.is_ok() {
                observer.on_started(5678);
            }
            self.result.clone()
        }
    }

    struct FakeBackend<'a> {
        apps: Vec<InstalledApp>,
        runner: &'a dyn ProcessRunner,
        elevation: &'a dyn ElevationBroker,
    }

    impl CliBackend for FakeBackend<'_> {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Ok(self.apps.clone())
        }

        fn runner(&self) -> &dyn ProcessRunner {
            self.runner
        }

        fn elevation(&self) -> &dyn ElevationBroker {
            self.elevation
        }

        fn scan(&self, _target: &str) -> Result<LeftoverPreviewSession, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn clean(&self, _session: &LeftoverPreviewSession) -> Result<BackupManifest, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn prepare_restore(&self, _backup_id: &str) -> Result<RestorePlan, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn restore(
            &self,
            _backup_id: &str,
            _overwrite_existing: bool,
        ) -> Result<RestoreReport, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }
    }

    fn execute(
        args: &[&str],
        backend: &dyn CliBackend,
        input: &str,
        terminal: bool,
    ) -> (anyhow::Result<u32>, String, String) {
        let cli = parse(args);
        let mut input = Cursor::new(input.as_bytes().to_vec());
        let mut output = Vec::new();
        let mut error = Vec::new();
        let mut io = CliIo {
            input: &mut input,
            output: &mut output,
            error: &mut error,
            terminal_input: terminal,
        };
        let result = run_cli(cli, backend, &mut io);
        (
            result,
            String::from_utf8(output).expect("stdout"),
            String::from_utf8(error).expect("stderr"),
        )
    }

    #[test]
    fn parses_list_flags() {
        assert!(matches!(
            parse(&["list", "--json"]).command,
            Command::List {
                json: true,
                all: false
            }
        ));
        assert!(matches!(
            parse(&["list", "--all"]).command,
            Command::List {
                json: false,
                all: true
            }
        ));
    }

    #[test]
    fn parses_uninstall_contract_flags() {
        match parse(&[
            "uninstall",
            "Contoso App",
            "--silent",
            "--yes",
            "--dry-run",
            "--json",
            "--timeout",
            "12",
        ])
        .command
        {
            Command::Uninstall {
                target,
                silent,
                yes,
                dry_run,
                json,
                timeout,
            } => {
                assert_eq!(target, "Contoso App");
                assert!(silent);
                assert!(yes);
                assert!(dry_run);
                assert!(json);
                assert_eq!(timeout, 12);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_subcommand() {
        assert!(Cli::try_parse_from(["unis", "remove", "Contoso"]).is_err());
    }

    #[test]
    fn dry_run_json_is_stable_and_never_starts_process() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, output, _) = execute(
            &[
                "uninstall",
                "Contoso App",
                "--silent",
                "--dry-run",
                "--json",
            ],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["plan"]["mode"], "silent");
        assert_eq!(value["plan"]["command"]["kind"], "exe");
        assert!(value.get("result").is_none());
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn noninteractive_without_yes_requires_confirmation() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, _, _) = execute(
            &["uninstall", "Contoso App", "--silent"],
            &backend,
            "",
            false,
        );

        assert!(result.is_err());
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn declined_confirmation_returns_user_cancel_code() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, _, _) = execute(&["uninstall", "Contoso App"], &backend, "n\n", true);

        assert_eq!(result.expect("exit code"), 1602);
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn reboot_required_keeps_raw_contract_exit_code_and_json() {
        let runner = FakeRunner::exited(3010);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 3010);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], false);
        assert_eq!(value["result"]["outcome"], "success_reboot_required");
        assert_eq!(value["result"]["exit_code"], 3010);
        assert_eq!(value["result"]["elevated"], false);
    }

    #[test]
    fn uac_cancel_returns_1602_and_json_result() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Err(PlatformError::ElevationCancelled),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::Machine)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 1602);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["outcome"], "user_cancelled");
        assert_eq!(value["result"]["elevated"], true);
        assert_eq!(value["result"]["exit_code"], serde_json::Value::Null);
    }

    #[test]
    fn timeout_prompt_can_request_termination() {
        let runner = FakeRunner::timed_out();
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, _, _) = execute(
            &["uninstall", "Contoso App", "--yes", "--timeout", "1"],
            &backend,
            "t\n",
            true,
        );

        assert_eq!(result.expect("exit code"), 1603);
        assert_eq!(
            runner.timeout_decisions.borrow().as_slice(),
            [TimeoutDecision::Terminate]
        );
    }

    #[test]
    fn timeout_prompt_eof_leaves_process_running() {
        let runner = FakeRunner::timed_out();
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![app(InstallScope::CurrentUser)],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, _, _) = execute(
            &["uninstall", "Contoso App", "--yes", "--timeout", "1"],
            &backend,
            "",
            true,
        );

        assert_eq!(result.expect("exit code"), 1603);
        assert_eq!(
            runner.timeout_decisions.borrow().as_slice(),
            [TimeoutDecision::StopWaiting]
        );
    }

    #[test]
    fn exit_code_mapping_covers_contract_classes() {
        let base = UninstallResult {
            app_id: "id".to_string(),
            app_name: "Contoso".to_string(),
            mode: UninstallMode::Silent,
            outcome: ExitOutcome::Success,
            exit_code: Some(0),
            elevated: false,
            process_left_running: false,
        };
        assert_eq!(exit_code_for_result(&base), 0);
        assert_eq!(
            exit_code_for_result(&UninstallResult {
                outcome: ExitOutcome::SuccessRebootRequired,
                exit_code: Some(1641),
                ..base.clone()
            }),
            1641
        );
        assert_eq!(
            exit_code_for_result(&UninstallResult {
                outcome: ExitOutcome::UserCancelled,
                exit_code: Some(1602),
                ..base.clone()
            }),
            1602
        );
        assert_eq!(
            exit_code_for_result(&UninstallResult {
                outcome: ExitOutcome::WaitCancelled,
                exit_code: None,
                process_left_running: true,
                ..base.clone()
            }),
            EXIT_USER_CANCELLED
        );
        assert_eq!(
            exit_code_for_result(&UninstallResult {
                outcome: ExitOutcome::Failed,
                exit_code: Some(1603),
                ..base.clone()
            }),
            1603
        );
        assert_eq!(
            exit_code_for_result(&UninstallResult {
                outcome: ExitOutcome::TimedOut,
                exit_code: None,
                ..base
            }),
            1603
        );
    }

    fn classified(
        target: LeftoverTarget,
        classification: LeftoverClass,
        source: LeftoverSource,
        ownership: OwnershipEvidence,
        reason: LeftoverReason,
        size_bytes: Option<u64>,
    ) -> ClassifiedLeftover {
        ClassifiedLeftover {
            candidate: LeftoverCandidate {
                target,
                source,
                ownership,
                path_facts: Some(PathFacts::default()),
            },
            classification,
            reason,
            observed_size_bytes: size_bytes,
        }
    }

    fn fs(path: &str) -> LeftoverTarget {
        LeftoverTarget::FileSystem(path.into())
    }

    fn registry_key() -> LeftoverTarget {
        LeftoverTarget::RegistryKey(RegistryKeyRef::new(
            RegistryHive::CurrentUser,
            RegistryView::Registry64,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Contoso",
        ))
    }

    fn preview_session() -> LeftoverPreviewSession {
        LeftoverPreviewSession::from_report(&preview_report())
    }

    fn preview_session_with_diff() -> LeftoverPreviewSession {
        let mut report = preview_report();
        report.diff = Some(SnapshotDiff::default());
        LeftoverPreviewSession::from_report(&report)
    }

    fn preview_report() -> LeftoverReport {
        LeftoverReport {
            app_id: "registry:hkcu:64:Contoso".to_string(),
            app_name: "Contoso Editor".to_string(),
            items: vec![
                classified(
                    fs(r"C:\Program Files\Contoso"),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::RegisteredInstallLocation,
                    LeftoverReason::RegisteredInstallLocation,
                    Some(1536),
                ),
                classified(
                    registry_key(),
                    LeftoverClass::SafeToClean,
                    LeftoverSource::UninstallRegistryKey,
                    OwnershipEvidence::RegisteredUninstallEntry,
                    LeftoverReason::RegisteredUninstallKey,
                    None,
                ),
                classified(
                    fs(r"C:\Users\Contoso\AppData\Local\Contoso"),
                    LeftoverClass::NeedsReview,
                    LeftoverSource::ApplicationData,
                    OwnershipEvidence::NameMatch,
                    LeftoverReason::NameMatchRequiresReview,
                    Some(256),
                ),
                classified(
                    fs(r"C:\Windows\System32\Contoso"),
                    LeftoverClass::Protected,
                    LeftoverSource::InstallLocation,
                    OwnershipEvidence::VerifiedAssociation,
                    LeftoverReason::ProtectedSystemDirectory,
                    Some(64),
                ),
            ],
            diff: None,
        }
    }

    fn backup_manifest() -> BackupManifest {
        let mut manifest = BackupManifest::new("1700000000-contoso", 1_700_000_000);
        manifest.app_id = Some("registry:hkcu:64:Contoso".to_string());
        manifest.app_name = Some("Contoso Editor".to_string());
        manifest.entries.push(BackupEntry {
            target: fs(r"C:\Program Files\Contoso"),
            captured_at: 1_700_000_000,
            payload: BackupPayload::File {
                stored_path: "files/0001".to_string(),
                size_bytes: 3,
                sha256: sha256_hex(b"abc"),
                modified_unix: None,
            },
        });
        manifest
    }

    struct FakeServiceBackend {
        session: LeftoverPreviewSession,
        manifest: BackupManifest,
        plan: RestorePlan,
        report: RestoreReport,
        cleaned: RefCell<Vec<LeftoverPreviewSession>>,
        restored: RefCell<Vec<(String, bool)>>,
        runner: FakeRunner,
        elevation: FakeElevation,
    }

    impl FakeServiceBackend {
        fn new() -> Self {
            let manifest = backup_manifest();
            let plan = RestorePlan {
                manifest: manifest.clone(),
                items: vec![
                    RestorePlanItem {
                        target: fs(r"C:\Program Files\Contoso"),
                        exists: true,
                    },
                    RestorePlanItem {
                        target: registry_key(),
                        exists: false,
                    },
                ],
            };
            Self {
                session: preview_session(),
                manifest: manifest.clone(),
                plan,
                report: RestoreReport {
                    backup_id: manifest.id.clone(),
                    restored_count: 2,
                    overwritten_count: 1,
                },
                cleaned: RefCell::new(Vec::new()),
                restored: RefCell::new(Vec::new()),
                runner: FakeRunner::exited(0),
                elevation: FakeElevation {
                    result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
                    calls: RefCell::new(Vec::new()),
                },
            }
        }
    }

    impl CliBackend for FakeServiceBackend {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Ok(Vec::new())
        }

        fn runner(&self) -> &dyn ProcessRunner {
            &self.runner
        }

        fn elevation(&self) -> &dyn ElevationBroker {
            &self.elevation
        }

        fn scan(&self, _target: &str) -> Result<LeftoverPreviewSession, AppError> {
            Ok(self.session.clone())
        }

        fn clean(&self, session: &LeftoverPreviewSession) -> Result<BackupManifest, AppError> {
            self.cleaned.borrow_mut().push(session.clone());
            Ok(self.manifest.clone())
        }

        fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, AppError> {
            if backup_id == self.plan.manifest.id {
                Ok(self.plan.clone())
            } else {
                Err(AppError::Platform(PlatformError::BackupNotFound))
            }
        }

        fn restore(
            &self,
            backup_id: &str,
            overwrite_existing: bool,
        ) -> Result<RestoreReport, AppError> {
            self.restored
                .borrow_mut()
                .push((backup_id.to_string(), overwrite_existing));
            Ok(self.report.clone())
        }
    }

    #[test]
    fn parses_scan_and_restore_contract_flags() {
        match parse(&[
            "scan",
            "Contoso App",
            "--include-review",
            "--yes",
            "--dry-run",
            "--json",
        ])
        .command
        {
            Command::Scan {
                target,
                include_review,
                yes,
                dry_run,
                json,
            } => {
                assert_eq!(target, "Contoso App");
                assert!(include_review);
                assert!(yes);
                assert!(dry_run);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        match parse(&[
            "restore",
            "1700000000-contoso",
            "--overwrite",
            "--dry-run",
            "--json",
        ])
        .command
        {
            Command::Restore {
                backup_id,
                overwrite,
                dry_run,
                json,
            } => {
                assert_eq!(backup_id, "1700000000-contoso");
                assert!(overwrite);
                assert!(dry_run);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn scan_dry_run_json_is_grouped_and_never_cleans() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &["scan", "Contoso App", "--dry-run", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["cancelled"], false);
        assert!(value.get("backup").is_none());
        assert_eq!(value["preview"]["app_name"], "Contoso Editor");
        assert_eq!(
            value["preview"]["items"].as_array().expect("items").len(),
            4
        );
        assert_eq!(value["selection"]["selected_count"], 2);
        assert_eq!(value["selection"]["selected_safe"], 2);
        assert_eq!(value["selection"]["selected_review"], 0);
        assert_eq!(value["selection"]["total_protected"], 1);
        assert_eq!(value["selection"]["selected_bytes"], 1536);
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn scan_human_dry_run_groups_items_without_changes() {
        let backend = FakeServiceBackend::new();
        let (result, output, error) =
            execute(&["scan", "Contoso App", "--dry-run"], &backend, "", false);

        assert_eq!(result.expect("exit code"), 0);
        assert!(error.is_empty());
        assert!(output.contains("Safe to clean (2):"));
        assert!(output.contains("Needs review (1):"));
        assert!(output.contains("Protected (1):"));
        assert!(output.contains("[x] C:\\Program Files\\Contoso (1.5 KB)"));
        assert!(output.contains("[ ] C:\\Users\\Contoso\\AppData\\Local\\Contoso (256 B)"));
        assert!(output.contains("[-] C:\\Windows\\System32\\Contoso (64 B)"));
        assert!(
            output
                .contains("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Contoso")
        );
        assert!(output.contains("Dry run: nothing was changed."));
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn scan_requires_confirmation_and_reports_cancellation() {
        let backend = FakeServiceBackend::new();
        let (result, _, _) = execute(&["scan", "Contoso App"], &backend, "", false);
        assert!(result.is_err());
        assert!(backend.cleaned.borrow().is_empty());

        let (result, output, _) =
            execute(&["scan", "Contoso App", "--json"], &backend, "n\n", true);
        assert_eq!(result.expect("exit code"), EXIT_USER_CANCELLED);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["cancelled"], true);
        assert!(value.get("backup").is_none());
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn scan_cleans_safe_items_and_emits_backup_json() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &["scan", "Contoso App", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let cleaned = backend.cleaned.borrow();
        assert_eq!(cleaned.len(), 1);
        assert_eq!(
            cleaned[0].selected_targets(),
            vec![fs(r"C:\Program Files\Contoso"), registry_key()]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], false);
        assert_eq!(value["cancelled"], false);
        assert_eq!(value["selection"]["selected_count"], 2);
        assert_eq!(value["backup"]["id"], "1700000000-contoso");
        assert_eq!(
            value["backup"]["entries"]
                .as_array()
                .expect("entries")
                .len(),
            1
        );
    }

    #[test]
    fn scan_include_review_selects_review_items_explicitly() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &["scan", "Contoso App", "--include-review", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let cleaned = backend.cleaned.borrow();
        assert_eq!(cleaned[0].selected_targets().len(), 3);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["selection"]["selected_review"], 1);
    }

    #[test]
    fn scan_with_empty_selection_does_not_prompt_or_clean() {
        let mut backend = FakeServiceBackend::new();
        let report = LeftoverReport {
            app_id: "scan:contoso".to_string(),
            app_name: "Contoso".to_string(),
            items: vec![classified(
                fs(r"C:\ProgramData\Contoso"),
                LeftoverClass::NeedsReview,
                LeftoverSource::ApplicationData,
                OwnershipEvidence::NameMatch,
                LeftoverReason::NameMatchRequiresReview,
                Some(10),
            )],
            diff: None,
        };
        backend.session = LeftoverPreviewSession::from_report(&report);

        let (result, output, _) = execute(&["scan", "Contoso", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["selection"]["selected_count"], 0);
        assert!(value.get("backup").is_none());
        assert!(backend.cleaned.borrow().is_empty());

        let (result, output, _) = execute(&["scan", "Contoso"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("--include-review"));
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn restore_dry_run_and_conflict_exit_codes() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--dry-run", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["plan"]["manifest"]["id"], "1700000000-contoso");
        assert_eq!(value["plan"]["items"][0]["exists"], true);
        assert_eq!(value["plan"]["items"][1]["exists"], false);
        assert!(value.get("result").is_none());
        assert!(backend.restored.borrow().is_empty());

        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), EXIT_RESTORE_CONFLICT);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], false);
        assert_eq!(value["plan"]["items"][0]["exists"], true);
        assert!(value.get("result").is_none());
        assert!(backend.restored.borrow().is_empty());

        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--overwrite", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(
            *backend.restored.borrow(),
            vec![("1700000000-contoso".to_string(), true)]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], false);
        assert_eq!(value["result"]["restored_count"], 2);
        assert_eq!(value["result"]["overwritten_count"], 1);
    }

    #[test]
    fn restore_conflict_human_output_explains_overwrite_flag() {
        let backend = FakeServiceBackend::new();
        let (result, output, error) =
            execute(&["restore", "1700000000-contoso"], &backend, "", false);
        assert_eq!(result.expect("exit code"), EXIT_RESTORE_CONFLICT);
        assert!(output.contains("[exists] C:\\Program Files\\Contoso"));
        assert!(output.contains(
            "[new] HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Contoso"
        ));
        assert!(error.contains("--overwrite"));
        assert!(backend.restored.borrow().is_empty());
    }

    #[test]
    fn restore_without_conflicts_runs_without_overwrite_flag() {
        let mut backend = FakeServiceBackend::new();
        backend
            .plan
            .items
            .iter_mut()
            .for_each(|item| item.exists = false);
        backend.report.overwritten_count = 0;
        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(
            *backend.restored.borrow(),
            vec![("1700000000-contoso".to_string(), false)]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["overwritten_count"], 0);
    }

    struct RecordingRunner {
        events: Rc<RefCell<Vec<String>>>,
        outcome: Result<ProcessRunOutcome, PlatformError>,
    }

    impl RecordingRunner {
        fn exited(events: Rc<RefCell<Vec<String>>>, exit_code: u32) -> Self {
            Self {
                events,
                outcome: Ok(ProcessRunOutcome::Exited { exit_code }),
            }
        }
    }

    impl ProcessRunner for RecordingRunner {
        fn run(
            &self,
            _spec: &ProcessSpec,
            _timeout: Option<Duration>,
            observer: &mut dyn ProcessObserver,
        ) -> Result<ProcessRunOutcome, PlatformError> {
            self.events.borrow_mut().push("run".to_string());
            observer.on_started(1234);
            self.outcome.clone()
        }
    }

    struct FlowBackend {
        events: Rc<RefCell<Vec<String>>>,
        apps: Vec<InstalledApp>,
        runner: RecordingRunner,
        elevation: FakeElevation,
        baseline: Option<LeftoverSnapshotSession>,
        session: LeftoverPreviewSession,
        fail_scan: bool,
    }

    impl FlowBackend {
        fn new(
            events: Rc<RefCell<Vec<String>>>,
            exit_code: u32,
            baseline: Option<LeftoverSnapshotSession>,
            session: LeftoverPreviewSession,
        ) -> Self {
            Self {
                events: events.clone(),
                apps: vec![app(InstallScope::CurrentUser)],
                runner: RecordingRunner::exited(events, exit_code),
                elevation: FakeElevation {
                    result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
                    calls: RefCell::new(Vec::new()),
                },
                baseline,
                session,
                fail_scan: false,
            }
        }

        fn stopped_waiting(mut self) -> Self {
            self.runner.outcome = Ok(ProcessRunOutcome::StoppedWaiting);
            self
        }
    }

    impl CliBackend for FlowBackend {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Ok(self.apps.clone())
        }

        fn runner(&self) -> &dyn ProcessRunner {
            &self.runner
        }

        fn elevation(&self) -> &dyn ElevationBroker {
            &self.elevation
        }

        fn capture_leftover_baseline(
            &self,
            _app: &InstalledApp,
        ) -> Option<LeftoverSnapshotSession> {
            self.events.borrow_mut().push("baseline".to_string());
            self.baseline.clone()
        }

        fn scan_after_uninstall(
            &self,
            _app: &InstalledApp,
            baseline: Option<&LeftoverSnapshotSession>,
        ) -> Result<LeftoverPreviewSession, AppError> {
            self.events.borrow_mut().push(if baseline.is_some() {
                "scan:baseline".to_string()
            } else {
                "scan:standalone".to_string()
            });
            if self.fail_scan {
                Err(AppError::Platform(PlatformError::Unsupported))
            } else {
                Ok(self.session.clone())
            }
        }

        fn scan(&self, _target: &str) -> Result<LeftoverPreviewSession, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn clean(&self, _session: &LeftoverPreviewSession) -> Result<BackupManifest, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn prepare_restore(&self, _backup_id: &str) -> Result<RestorePlan, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn restore(
            &self,
            _backup_id: &str,
            _overwrite_existing: bool,
        ) -> Result<RestoreReport, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }
    }

    fn baseline_session() -> LeftoverSnapshotSession {
        LeftoverSnapshotSession {
            locations: SystemLocations::default(),
            plan: SnapshotPlan::default(),
            snapshot: UninstallSnapshot::default(),
        }
    }

    #[test]
    fn uninstall_captures_baseline_before_running_and_reports_leftovers_in_json() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(
            events.clone(),
            0,
            Some(baseline_session()),
            preview_session_with_diff(),
        );

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(
            *events.borrow(),
            [
                "baseline".to_string(),
                "run".to_string(),
                "scan:baseline".to_string()
            ]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["outcome"], "success");
        assert_eq!(value["leftovers"]["selection"]["selected_count"], 2);
        assert_eq!(
            value["leftovers"]["preview"]["items"]
                .as_array()
                .map(Vec::len),
            Some(4)
        );
        assert!(value["leftovers"].get("diff").is_some());
        assert!(value.get("backup").is_none());
    }

    #[test]
    fn uninstall_human_output_shows_leftovers_without_cleaning_them() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(
            events,
            0,
            Some(baseline_session()),
            preview_session_with_diff(),
        );

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Uninstall completed: Contoso App"));
        assert!(output.contains("compared with the pre-uninstall snapshot"));
        assert!(output.contains("Safe to clean (2):"));
        assert!(output.contains("Nothing was cleaned automatically"));
    }

    #[test]
    fn uninstall_scans_without_baseline_when_snapshot_capture_returns_none() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(events.clone(), 0, None, preview_session());

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(
            *events.borrow(),
            [
                "baseline".to_string(),
                "run".to_string(),
                "scan:standalone".to_string()
            ]
        );
        assert!(output.contains("pre-uninstall snapshot unavailable"));
    }

    #[test]
    fn failed_uninstall_does_not_scan_leftovers() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(
            events.clone(),
            1603,
            Some(baseline_session()),
            preview_session_with_diff(),
        );

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 1603);
        assert_eq!(
            *events.borrow(),
            ["baseline".to_string(), "run".to_string()]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert!(value.get("leftovers").is_none());
    }

    #[test]
    fn stopped_waiting_uninstall_reports_exit_code_without_scanning() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(
            events.clone(),
            0,
            Some(baseline_session()),
            preview_session_with_diff(),
        )
        .stopped_waiting();

        let (result, output, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 1602);
        assert_eq!(
            *events.borrow(),
            ["baseline".to_string(), "run".to_string()]
        );
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["outcome"], "wait_cancelled");
        assert_eq!(value["result"]["exit_code"], serde_json::Value::Null);
        assert_eq!(value["result"]["process_left_running"], true);
        assert!(value.get("leftovers").is_none());
    }

    #[test]
    fn leftover_scan_failure_keeps_uninstall_result_and_warns() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut backend = FlowBackend::new(
            events,
            0,
            Some(baseline_session()),
            preview_session_with_diff(),
        );
        backend.fail_scan = true;

        let (result, output, error) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["outcome"], "success");
        assert!(value.get("leftovers").is_none());
        assert!(error.contains("Warning: could not scan leftovers"));
    }
}
