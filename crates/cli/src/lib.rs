//! Command-line interface for unis.

pub mod mcp;

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::bail;
use clap::{Parser, Subcommand};
use serde::Serialize;
use unis_app::{
    AppError, CleanupMode, CleanupOutcome, LeftoverPreviewSession, LeftoverSnapshotSession,
    backup_selected_leftovers, delete_selected_leftovers, execute_uninstall, plan_uninstall,
    prepare_restore, resolve_target, restore_backup, restore_backup_selected,
    scan_global_leftovers, scan_leftovers, scan_leftovers_after_uninstall,
    scan_leftovers_by_target, scan_leftovers_for_path, try_capture_leftover_session,
};
use unis_core::{
    BackupManifest, ExitOutcome, HistoryKind, InstalledApp, JobState, LeftoverClass,
    LeftoverPreview, LeftoverSelectionSummary, LeftoverTarget, OccupancyState,
    OccupancyUnknownReason, OperationHistory, OwnerObservation, OwnerWindow, OwnershipLookup,
    PlannedUninstallCommand, RegistryHive, RegistryKeyRef, RegistryView, RemovalState,
    SnapshotDiff, TargetOccupancy, UninstallMode, UninstallPlan, UninstallReceipt, UninstallResult,
};
use unis_platform::{
    ElevationBroker, PlatformError, ProcessRunner, RestorePlan, RestorePlanItem, RestoreReport,
    SelfUninstallReport, TimeoutDecision, WindowsElevationBroker, WindowsProcessRunner,
};

const DEFAULT_TIMEOUT_SECONDS: u64 = 30 * 60;
/// Exit code used when the user declines a destructive prompt.
pub const EXIT_USER_CANCELLED: u32 = 1602;
/// Exit code used when restoring would overwrite existing targets.
pub const EXIT_RESTORE_CONFLICT: u32 = 183;

#[derive(Debug, Parser)]
#[command(
    name = "unis",
    version,
    about = "Windows uninstall utility",
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// Uninstall unis itself.
    #[arg(long = "uninstall")]
    pub self_uninstall: bool,
    /// Clean unis-owned data without prompting or launching the uninstaller (installer hook).
    #[arg(long, requires = "self_uninstall")]
    pub quiet: bool,
    /// Skip the confirmation prompt for --uninstall.
    #[arg(long, requires = "self_uninstall")]
    pub yes: bool,
    /// Show what --uninstall would do without changing anything.
    #[arg(long, requires = "self_uninstall")]
    pub dry_run: bool,
    /// Print machine-readable JSON for --uninstall.
    #[arg(long, requires = "self_uninstall")]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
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
        /// Use an inferred, allow-listed silent switch when QuietUninstallString is absent.
        #[arg(long)]
        use_inferred_silent: bool,
        /// Build a guarded force-removal plan when an entry is broken or missing its uninstaller.
        #[arg(long)]
        force: bool,
        /// Explicitly unlock high-risk actions (non-allow-listed paths, system components, AppX removal).
        #[arg(long)]
        allow_high_risk: bool,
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
    /// Show rich metadata, signature status, inferred silent hints, cohorts, and disk footprint.
    Info {
        /// Application id or exact name.
        target: String,
        /// Compute true disk footprint breakdown (program files, user data, caches & logs).
        #[arg(long)]
        footprint: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Discover applications in external user ecosystems (Scoop, WinGet portable, Steam, Epic).
    Ecosystems {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Manage persisted leftover scan exclusions.
    Exclusions {
        #[command(subcommand)]
        action: ExclusionsAction,
        /// Print machine-readable JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Scan for leftovers of an application.
    Scan {
        /// Application id or exact name.
        target: Option<String>,
        /// Scan this PC's allowed install and app data folders for leftovers of uninstalled apps.
        #[arg(long, conflicts_with_all = ["target", "path"])]
        global: bool,
        /// Resolve a `.lnk` shortcut, executable, or folder path and scan all associated items.
        #[arg(long, value_name = "PATH", conflicts_with_all = ["target", "global"])]
        path: Option<String>,
        /// Also select leftover items that need review.
        #[arg(long)]
        include_review: bool,
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
        /// Permanently delete selected leftovers without creating a backup.
        #[arg(long)]
        no_backup: bool,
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
        /// Restore only this 1-based item number from the backup; repeat for more items.
        #[arg(long = "item", value_name = "NUMBER")]
        item: Vec<usize>,
        /// Show what would be restored without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show recent uninstall, cleanup, and restore outcomes.
    History {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Find which installed app owns a file, folder, or open window.
    Owner {
        /// File or folder path to look up.
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// Process id of an open window to look up (see --windows).
        #[arg(long, value_name = "PID")]
        window: Option<u32>,
        /// List open windows with their process ids.
        #[arg(long)]
        windows: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check signed release channels for updates (Minisign + anti-downgrade verified).
    Update {
        /// Check for available updates without installing.
        #[arg(long, default_value_t = true)]
        check: bool,
        /// Override release channel (stable, rc, or nightly).
        #[arg(long, value_name = "CHANNEL")]
        channel: Option<String>,
        /// Optional HTTPS mirror base URL or proxy (`proxy:http://...`).
        #[arg(long, value_name = "URL")]
        mirror_or_proxy: Option<String>,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run an on-demand, read-only local MCP (Model Context Protocol) server over stdio.
    Mcp,
    /// Scan for broken references (dead PATH entries, Shell verbs, URL protocols, Firewall rules).
    Sweep {
        /// Also inspect Windows Firewall rules pointing to missing executables.
        #[arg(long)]
        include_firewall: bool,
        /// Include offline/removable drives instead of skipping them.
        #[arg(long)]
        include_offline_drives: bool,
        /// Show broken references without modifying anything.
        #[arg(long, default_value_t = true)]
        dry_run: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Preview in-place cache/log slimming or opt-in config reset without uninstalling an app.
    Slim {
        /// Application id or exact name.
        target: String,
        /// Also include configuration files (never selects user data or saves).
        #[arg(long)]
        include_config: bool,
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Manage user-registered portable app directories and scan child portable tools.
    Portable {
        #[command(subcommand)]
        action: PortableAction,
        /// Print machine-readable JSON.
        #[arg(long, global = true)]
        json: bool,
    },
    /// Analyze shared runtime references (VC++ / .NET / Java) statically across installed apps.
    Runtimes {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PortableAction {
    /// List registered portable-tool container roots.
    List,
    /// Register a portable-tool directory (container root is strictly protected from deletion).
    Add { path: String },
    /// Unregister a portable-tool directory.
    Remove { path: String },
    /// Scan top-level portable applications inside all registered directories.
    Scan,
}

#[derive(Debug, Subcommand)]
pub enum ExclusionsAction {
    /// List all excluded paths, registry keys, and app IDs.
    List,
    /// Add a filesystem path to the exclusion list.
    AddPath { path: String },
    /// Add a registry key path to the exclusion list.
    AddRegistry { key: String },
    /// Remove all persisted exclusions.
    Clear,
}

trait CliBackend {
    fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError>;

    fn runner(&self) -> &dyn ProcessRunner;

    fn elevation(&self) -> &dyn ElevationBroker;

    fn verify_uninstall(&self, app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt {
        let remaining = self.list_installed().ok();
        UninstallReceipt::after_vendor(app, result, remaining.as_deref(), None)
    }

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

    fn enrich_app(&self, app: &InstalledApp, compute_footprint: bool) -> unis_core::AppEnrichment {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        unis_app::enrich_app(app, compute_footprint, &cancel)
    }

    fn remove_appx_package(
        &self,
        full_name: &str,
        policy: &unis_core::HighRiskSettings,
    ) -> Result<UninstallReceipt, AppError> {
        unis_app::remove_appx_package_verified(full_name, policy)
    }

    fn discover_ecosystems(&self) -> Vec<unis_app::EcosystemApp> {
        unis_app::discover_ecosystem_apps()
    }

    fn check_for_updates(
        &self,
        settings: &unis_core::UpdateSettings,
    ) -> Result<unis_core::UpdateCheckResult, AppError> {
        unis_app::check_for_updates(settings)
    }

    fn scan_broken_refs(
        &self,
        include_firewall: bool,
        skip_offline_drives: bool,
    ) -> unis_core::BrokenRefSweepReport {
        unis_app::scan_broken_refs(include_firewall, skip_offline_drives)
    }

    fn plan_app_slimming(
        &self,
        app: &InstalledApp,
        include_config: bool,
    ) -> unis_core::SlimmingPlan {
        unis_app::plan_app_slimming(app, include_config)
    }

    fn analyze_shared_runtimes(&self, apps: &[InstalledApp]) -> Vec<unis_core::RuntimeAdvisory> {
        unis_app::analyze_shared_runtimes(apps)
    }

    fn scan(&self, target: &str) -> Result<LeftoverPreviewSession, AppError>;

    fn scan_global(&self) -> Result<LeftoverPreviewSession, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn scan_path(&self, _path: &str) -> Result<LeftoverPreviewSession, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn clean(
        &self,
        session: &LeftoverPreviewSession,
        mode: CleanupMode,
    ) -> Result<CleanupOutcome, AppError>;

    fn prepare_restore(&self, backup_id: &str) -> Result<RestorePlan, AppError>;

    fn restore(&self, backup_id: &str, overwrite_existing: bool)
    -> Result<RestoreReport, AppError>;

    fn restore_selected(
        &self,
        _backup_id: &str,
        _targets: &[LeftoverTarget],
        _overwrite_existing: bool,
    ) -> Result<RestoreReport, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn history(&self) -> Result<OperationHistory, AppError> {
        Ok(OperationHistory::default())
    }

    fn record_history(&self, _kind: HistoryKind) -> Result<(), AppError> {
        Ok(())
    }

    fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn lookup_owner_path(&self, _path: &str) -> Result<OwnershipLookup, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn lookup_owner_window(&self, _window: &OwnerWindow) -> Result<OwnershipLookup, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn clean_self_data(&self) -> Result<SelfUninstallReport, AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }

    fn installed_inno_uninstaller(&self) -> Option<PathBuf> {
        None
    }

    fn launch_inno_uninstaller(&self, _program: &Path) -> Result<(), AppError> {
        Err(AppError::Platform(PlatformError::Unsupported))
    }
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

    fn verify_uninstall(&self, app: &InstalledApp, result: &UninstallResult) -> UninstallReceipt {
        unis_app::verify_uninstall_system(app, result)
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

    fn scan_global(&self) -> Result<LeftoverPreviewSession, AppError> {
        scan_global_leftovers()
    }

    fn scan_path(&self, path: &str) -> Result<LeftoverPreviewSession, AppError> {
        scan_leftovers_for_path(path)
    }

    fn clean(
        &self,
        session: &LeftoverPreviewSession,
        mode: CleanupMode,
    ) -> Result<CleanupOutcome, AppError> {
        match mode {
            CleanupMode::Backup => backup_selected_leftovers(session),
            CleanupMode::Permanent => delete_selected_leftovers(session),
        }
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

    fn restore_selected(
        &self,
        backup_id: &str,
        targets: &[LeftoverTarget],
        overwrite_existing: bool,
    ) -> Result<RestoreReport, AppError> {
        restore_backup_selected(backup_id, targets, overwrite_existing)
    }

    fn history(&self) -> Result<OperationHistory, AppError> {
        unis_app::load_history()
    }

    fn record_history(&self, kind: HistoryKind) -> Result<(), AppError> {
        unis_app::record_history(kind).map(|_| ())
    }

    fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, AppError> {
        unis_app::list_owner_windows()
    }

    fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, AppError> {
        unis_app::lookup_owner_path(path)
    }

    fn lookup_owner_window(&self, window: &OwnerWindow) -> Result<OwnershipLookup, AppError> {
        unis_app::lookup_owner_window(window)
    }

    fn clean_self_data(&self) -> Result<SelfUninstallReport, AppError> {
        unis_app::clean_self_uninstall_data()
    }

    fn installed_inno_uninstaller(&self) -> Option<PathBuf> {
        unis_app::installed_inno_uninstaller()
    }

    fn launch_inno_uninstaller(&self, program: &Path) -> Result<(), AppError> {
        unis_app::launch_inno_uninstaller(program)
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
    let Cli {
        self_uninstall,
        quiet,
        yes,
        dry_run,
        json,
        command,
    } = cli;
    if self_uninstall {
        if command.is_some() {
            bail!("--uninstall cannot be combined with a subcommand");
        }
        return run_self_uninstall(backend, io, quiet, yes, dry_run, json);
    }
    if quiet || yes || dry_run || json {
        bail!("--quiet, --yes, --dry-run, and --json require --uninstall");
    }
    let Some(command) = command else {
        bail!("a subcommand is required; run `unis --help` for usage");
    };
    match command {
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
            use_inferred_silent,
            force,
            allow_high_risk,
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
            let policy = unis_core::HighRiskSettings {
                allow_system_components: allow_high_risk,
                allow_non_allowlisted_paths: allow_high_risk,
                allow_process_termination: allow_high_risk,
                allow_appx_removal: allow_high_risk,
            };

            if force {
                let force_plan = unis_app::plan_force_removal(app, &policy);
                if !force_plan.allowed_by_settings {
                    bail!("system component force removal requires --allow-high-risk");
                }
                if json {
                    serde_json::to_writer_pretty(&mut *io.output, &force_plan)?;
                    writeln!(io.output)?;
                } else {
                    writeln!(
                        io.output,
                        "Force removal plan for {} ({} item(s)):",
                        force_plan.app_name,
                        force_plan.items.len()
                    )?;
                    for item in &force_plan.items {
                        writeln!(
                            io.output,
                            "  [{:?}] {:?} — {}",
                            item.tier, item.target, item.reason
                        )?;
                    }
                }
                return Ok(0);
            }

            if let unis_core::AppSource::Appx { full_name, .. } = &app.source
                && allow_high_risk
            {
                if dry_run {
                    if json {
                        serde_json::to_writer_pretty(
                            &mut *io.output,
                            &serde_json::json!({
                                "dry_run": true,
                                "appx_full_name": full_name,
                                "removes_app_data": true,
                                "per_user_scope": true,
                            }),
                        )?;
                        writeln!(io.output)?;
                    } else {
                        writeln!(
                            io.output,
                            "Would remove Store/MSIX package {full_name} for the current user (app data deleted by default)."
                        )?;
                    }
                    return Ok(0);
                }
                if !yes
                    && !confirm(
                        io,
                        &format!(
                            "Remove Store/MSIX package {full_name} for current user (app data will be deleted)? [y/N] "
                        ),
                    )?
                {
                    return Ok(EXIT_USER_CANCELLED);
                }
                let receipt = backend.remove_appx_package(full_name, &policy)?;
                let recorded = backend.record_history(HistoryKind::Uninstall {
                    app_id: app.id.clone(),
                    app_name: app.name.clone(),
                    receipt: Some(receipt.clone()),
                    error: None,
                    rechecked_at: None,
                });
                if json {
                    serde_json::to_writer_pretty(&mut *io.output, &receipt)?;
                    writeln!(io.output)?;
                } else {
                    writeln!(
                        io.output,
                        "AppX package {} removal result: {:?}",
                        app.name, receipt.verification.state
                    )?;
                }
                warn_history(io, recorded)?;
                return Ok(0);
            }

            let mode = if silent || use_inferred_silent {
                UninstallMode::Silent
            } else {
                UninstallMode::Interactive
            };
            let plan = if use_inferred_silent {
                match plan_uninstall(app, UninstallMode::Silent) {
                    Ok(plan) => plan,
                    Err(_) => {
                        let enrichment = backend.enrich_app(app, false);
                        let Some(hint) = enrichment.silent_hint else {
                            bail!(
                                "no silent uninstall command or recognized installer fingerprint for {}",
                                app.name
                            );
                        };
                        unis_app::plan_inferred_silent_uninstall(app, &hint)?
                    }
                }
            } else {
                plan_uninstall(app, mode)?
            };

            if dry_run {
                if json {
                    write_json_output(io.output, true, &plan, None, None, None)?;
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
                write_result(io, json, &plan, &result, None, None)?;
                return Ok(exit_code_for_result(&result));
            }

            let baseline = backend.capture_leftover_baseline(app);
            let timeout = Some(Duration::from_secs(timeout));
            let outcome = {
                let mut observer = CliObserver { io };
                execute_uninstall(
                    &plan,
                    backend.runner(),
                    backend.elevation(),
                    timeout,
                    &mut observer,
                )
            };
            let result = match outcome {
                Ok(result) => result,
                Err(error) => {
                    let recorded = backend.record_history(HistoryKind::Uninstall {
                        app_id: app.id.clone(),
                        app_name: app.name.clone(),
                        receipt: None,
                        error: Some(error.to_string()),
                        rechecked_at: None,
                    });
                    warn_history(io, recorded)?;
                    return Err(error.into());
                }
            };
            let receipt = backend.verify_uninstall(app, &result);
            let recorded = backend.record_history(HistoryKind::Uninstall {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                receipt: Some(receipt.clone()),
                error: None,
                rechecked_at: None,
            });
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
            write_result(io, json, &plan, &result, Some(&receipt), leftovers.as_ref())?;
            if !json && let Some(session) = &leftovers {
                write_uninstall_leftovers(io.output, session)?;
            }
            if let Some(error) = leftover_error {
                writeln!(io.error, "Warning: could not scan leftovers: {error}")?;
            }
            warn_history(io, recorded)?;
            Ok(exit_code_for_result(&result))
        }
        Command::Scan {
            target,
            global,
            path,
            include_review,
            yes,
            no_backup,
            dry_run,
            json,
        } => {
            let modes =
                usize::from(global) + usize::from(target.is_some()) + usize::from(path.is_some());
            if modes > 1 {
                bail!("pass only one of a target name, --global, or --path");
            }
            if modes == 0 {
                bail!(
                    "a target is required; pass an application name or registry identifier, `--path <PATH>`, or `--global` to scan this PC"
                );
            }
            let scope = if global {
                "this PC".to_string()
            } else if let Some(path) = &path {
                path.clone()
            } else {
                target.clone().unwrap_or_default()
            };
            let mode = if no_backup {
                CleanupMode::Permanent
            } else {
                CleanupMode::Backup
            };
            let mut session = if global {
                backend.scan_global()?
            } else if let Some(path) = &path {
                backend.scan_path(path)?
            } else {
                backend.scan(&scope)?
            };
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
                    write_scan_output(io.output, dry_run, false, &session, &[], None, None)?;
                } else if dry_run {
                    writeln!(io.output, "Dry run: nothing would be cleaned.")?;
                } else if session.preview().is_empty() {
                    writeln!(io.output, "No leftovers found for {scope}.")?;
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
                    write_scan_output(io.output, true, false, &session, &[], None, None)?;
                } else if no_backup {
                    writeln!(
                        io.output,
                        "Dry run: selected leftovers would be permanently deleted without creating a backup."
                    )?;
                } else {
                    writeln!(io.output, "Dry run: nothing was changed.")?;
                }
                return Ok(0);
            }

            let prompt = if no_backup {
                "Permanently delete the selected leftovers without a backup? This cannot be undone. [y/N] "
            } else {
                "Clean the selected leftovers? [y/N] "
            };
            if !yes && !confirm(io, prompt)? {
                if json {
                    write_scan_output(io.output, false, true, &session, &[], None, None)?;
                } else {
                    writeln!(io.output, "Cleanup cancelled.")?;
                }
                return Ok(EXIT_USER_CANCELLED);
            }

            let outcome = backend.clean(&session, mode)?;
            let recorded = match cleanup_history_kind(session.preview(), &outcome) {
                Some(kind) => backend.record_history(kind),
                None => Ok(()),
            };
            match outcome {
                CleanupOutcome::Completed {
                    manifest,
                    skipped_targets,
                    blocked_targets,
                } => {
                    if json {
                        write_scan_output(
                            io.output,
                            false,
                            false,
                            &session,
                            &blocked_targets,
                            Some(&manifest),
                            None,
                        )?;
                    } else {
                        writeln!(
                            io.output,
                            "Cleaned {} item(s) into backup {}. Restore with: unis restore {}",
                            manifest.entries.len(),
                            manifest.id,
                            manifest.id
                        )?;
                        if skipped_targets > 0 {
                            writeln!(
                                io.output,
                                "Skipped {skipped_targets} selected item(s) that no longer exist."
                            )?;
                        }
                        if !blocked_targets.is_empty() {
                            write_blocked_targets(io.output, &blocked_targets)?;
                        }
                    }
                }
                CleanupOutcome::Deleted {
                    deleted_targets,
                    skipped_targets,
                    blocked_targets,
                } => {
                    if json {
                        write_scan_output(
                            io.output,
                            false,
                            false,
                            &session,
                            &blocked_targets,
                            None,
                            Some((deleted_targets, skipped_targets)),
                        )?;
                    } else {
                        writeln!(
                            io.output,
                            "Permanently deleted {deleted_targets} item(s) without creating a backup."
                        )?;
                        if skipped_targets > 0 {
                            writeln!(
                                io.output,
                                "Skipped {skipped_targets} selected item(s) that no longer exist."
                            )?;
                        }
                        if !blocked_targets.is_empty() {
                            write_blocked_targets(io.output, &blocked_targets)?;
                        }
                    }
                }
                CleanupOutcome::Blocked { blocked_targets } => {
                    if json {
                        write_scan_output(
                            io.output,
                            false,
                            false,
                            &session,
                            &blocked_targets,
                            None,
                            None,
                        )?;
                    } else {
                        writeln!(
                            io.output,
                            "Nothing was cleaned: no selected item was both free and still present."
                        )?;
                        write_blocked_targets(io.output, &blocked_targets)?;
                    }
                }
                CleanupOutcome::NothingToDo => {
                    if json {
                        write_scan_output(io.output, false, false, &session, &[], None, None)?;
                    } else {
                        writeln!(
                            io.output,
                            "Nothing was cleaned: the selected leftovers no longer exist."
                        )?;
                    }
                }
                CleanupOutcome::Cancelled(_) => {
                    unreachable!("the CLI cleanup path never cancels")
                }
            }
            warn_history(io, recorded)?;
            Ok(0)
        }
        Command::Restore {
            backup_id,
            overwrite,
            item,
            dry_run,
            json,
        } => {
            let plan = backend.prepare_restore(&backup_id)?;
            let selected_items = select_restore_items(&plan, &item)?;
            let view = match &selected_items {
                Some(items) => RestorePlan {
                    manifest: plan.manifest.clone(),
                    items: items.clone(),
                },
                None => plan.clone(),
            };
            let conflicts = view.conflict_count();
            if dry_run {
                if json {
                    write_restore_output(io.output, true, &view, None)?;
                } else {
                    write_restore_plan(io.output, &view)?;
                    writeln!(io.output, "Dry run: nothing was changed.")?;
                }
                return Ok(0);
            }
            if conflicts > 0 && !overwrite {
                if json {
                    write_restore_output(io.output, false, &view, None)?;
                } else {
                    write_restore_plan(io.output, &view)?;
                    writeln!(
                        io.error,
                        "Restoring would overwrite {conflicts} existing target(s); pass --overwrite to replace them."
                    )?;
                }
                return Ok(EXIT_RESTORE_CONFLICT);
            }
            let selected_targets: Option<Vec<LeftoverTarget>> = selected_items.map(|items| {
                items
                    .into_iter()
                    .map(|item| item.target)
                    .collect::<Vec<_>>()
            });
            let report = match &selected_targets {
                Some(targets) => backend.restore_selected(&backup_id, targets, overwrite)?,
                None => backend.restore(&backup_id, overwrite)?,
            };
            if json {
                write_restore_output(io.output, false, &view, Some(&report))?;
            } else {
                writeln!(
                    io.output,
                    "Restored {} item(s) from backup {} ({} overwritten).",
                    report.restored_count, report.backup_id, report.overwritten_count
                )?;
            }
            let recorded = backend.record_history(HistoryKind::Restore {
                backup_id: report.backup_id.clone(),
                restored_targets: report.restored_count,
                overwritten_targets: report.overwritten_count,
                selected: selected_targets.is_some(),
            });
            warn_history(io, recorded)?;
            Ok(0)
        }
        Command::Mcp => {
            struct CliMcpAdapter<'a>(&'a dyn CliBackend);
            impl mcp::McpBackend for CliMcpAdapter<'_> {
                fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
                    self.0.list_installed()
                }
                fn enrich_app(
                    &self,
                    app: &InstalledApp,
                    compute_footprint: bool,
                ) -> unis_core::AppEnrichment {
                    self.0.enrich_app(app, compute_footprint)
                }
                fn history(&self) -> Result<OperationHistory, AppError> {
                    self.0.history()
                }
                fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, AppError> {
                    self.0.lookup_owner_path(path)
                }
                fn scan_leftovers_preview(
                    &self,
                    target: &str,
                ) -> Result<LeftoverPreview, AppError> {
                    Ok(self.0.scan(target)?.preview().clone())
                }
                fn list_backups(&self) -> Result<Vec<unis_core::BackupSummary>, AppError> {
                    unis_app::list_backups()
                }
            }
            let adapter = CliMcpAdapter(backend);
            mcp::serve_stdio(&mut *io.input, &mut *io.output, &adapter)?;
            Ok(0)
        }
        Command::Sweep {
            include_firewall,
            include_offline_drives,
            dry_run: _,
            json,
        } => {
            let report = backend.scan_broken_refs(include_firewall, !include_offline_drives);
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &report)?;
                writeln!(io.output)?;
            } else {
                writeln!(
                    io.output,
                    "Scanned {} reference(s): {} broken on fixed local drives, {} skipped on removable/offline drives.",
                    report.scanned_count,
                    report.broken.len(),
                    report.skipped_offline_or_removable.len()
                )?;
                for item in &report.broken {
                    writeln!(
                        io.output,
                        "  [{:?}] {} -> {} ({})",
                        item.kind, item.source_location, item.target_path, item.note
                    )?;
                }
            }
            Ok(0)
        }
        Command::Slim {
            target,
            include_config,
            json,
        } => {
            let apps = backend.list_installed()?;
            let app = resolve_target(&apps, &target)?;
            let plan = backend.plan_app_slimming(app, include_config);
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &plan)?;
                writeln!(io.output)?;
            } else {
                writeln!(
                    io.output,
                    "Slimming plan for {}: {} selected target(s) ({} bytes), {} protected user-data path(s) skipped (backup on by default).",
                    plan.app_name,
                    plan.selected_targets().len(),
                    plan.selected_bytes(),
                    plan.protected_user_data_skipped
                )?;
            }
            Ok(0)
        }
        Command::Portable { action, json } => {
            let mut settings = unis_app::load_ui_settings().unwrap_or_default();
            match action {
                PortableAction::List => {
                    if json {
                        serde_json::to_writer_pretty(&mut *io.output, &settings.portable_roots)?;
                        writeln!(io.output)?;
                    } else if settings.portable_roots.is_empty() {
                        writeln!(io.output, "No portable directories registered.")?;
                    } else {
                        for root in &settings.portable_roots {
                            writeln!(io.output, "{root}")?;
                        }
                    }
                }
                PortableAction::Add { path } => {
                    let registered = unis_app::register_portable_root(&mut settings, &path)
                        .map_err(|msg| anyhow::anyhow!(msg))?;
                    let _ = unis_app::save_ui_settings(&settings);
                    if json {
                        serde_json::to_writer_pretty(
                            &mut *io.output,
                            &serde_json::json!({ "added": registered, "roots": settings.portable_roots }),
                        )?;
                        writeln!(io.output)?;
                    } else {
                        writeln!(
                            io.output,
                            "Registered portable root: {registered} (container root is protected from deletion)."
                        )?;
                    }
                }
                PortableAction::Remove { path } => {
                    let before = settings.portable_roots.len();
                    settings
                        .portable_roots
                        .retain(|r| !r.eq_ignore_ascii_case(path.trim()));
                    let _ = unis_app::save_ui_settings(&settings);
                    if json {
                        serde_json::to_writer_pretty(
                            &mut *io.output,
                            &serde_json::json!({ "removed": before.saturating_sub(settings.portable_roots.len()), "roots": settings.portable_roots }),
                        )?;
                        writeln!(io.output)?;
                    } else {
                        writeln!(io.output, "Removed portable root matching {path}.")?;
                    }
                }
                PortableAction::Scan => {
                    let apps =
                        unis_app::discover_registered_portable_apps(&settings.portable_roots);
                    if json {
                        serde_json::to_writer_pretty(&mut *io.output, &apps)?;
                        writeln!(io.output)?;
                    } else if apps.is_empty() {
                        writeln!(io.output, "No portable applications discovered.")?;
                    } else {
                        for entry in &apps {
                            writeln!(io.output, "{} ({})", entry.name, entry.app_folder.display())?;
                        }
                    }
                }
            }
            Ok(0)
        }
        Command::Runtimes { json } => {
            let apps = backend.list_installed()?;
            let advisories = backend.analyze_shared_runtimes(&apps);
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &advisories)?;
                writeln!(io.output)?;
            } else if advisories.is_empty() {
                writeln!(io.output, "No shared runtime packages detected.")?;
            } else {
                for adv in &advisories {
                    writeln!(
                        io.output,
                        "[{}] {} — {}",
                        match adv.status {
                            unis_core::RuntimeAdvisoryStatus::ReferencedByApps => "REFERENCED",
                            unis_core::RuntimeAdvisoryStatus::NoStaticReferenceFound =>
                                "NO STATIC REF",
                        },
                        adv.runtime_name,
                        adv.note
                    )?;
                }
            }
            Ok(0)
        }
        Command::History { json } => {
            let history = backend.history()?;
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &history)?;
                writeln!(io.output)?;
            } else {
                write_history(io.output, &history)?;
            }
            Ok(0)
        }
        Command::Update {
            check: _,
            channel,
            mirror_or_proxy,
            json,
        } => {
            let mut settings = unis_app::load_ui_settings()
                .map(|s| s.updates)
                .unwrap_or_default();
            if let Some(ch) = channel {
                settings.channel = match ch.to_ascii_lowercase().as_str() {
                    "stable" => unis_core::UpdateChannel::Stable,
                    "rc" => unis_core::UpdateChannel::Rc,
                    "nightly" => unis_core::UpdateChannel::Nightly,
                    other => {
                        bail!("unknown update channel '{other}' (expected stable, rc, or nightly)")
                    }
                };
            }
            if let Some(m) = mirror_or_proxy {
                match unis_core::normalize_update_route(&m) {
                    Ok(Some(route)) => {
                        if let Some(proxy) = route.strip_prefix("proxy:") {
                            settings.proxy = Some(proxy.to_string());
                        } else {
                            settings.mirror_or_proxy = Some(route);
                        }
                    }
                    Ok(None) => {
                        settings.mirror_or_proxy = None;
                    }
                    Err(_) => {
                        settings.mirror_or_proxy = Some(m);
                    }
                }
            }
            let result = backend.check_for_updates(&settings)?;
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &result)?;
                writeln!(io.output)?;
            } else {
                match &result {
                    unis_core::UpdateCheckResult::UpToDate {
                        current_version,
                        channel,
                    } => {
                        writeln!(
                            io.output,
                            "unis {current_version} is up to date ({} channel).",
                            unis_core::channel_slug(*channel)
                        )?;
                    }
                    unis_core::UpdateCheckResult::UpdateAvailable {
                        current_version,
                        manifest,
                        ..
                    } => {
                        writeln!(
                            io.output,
                            "Update available: {} -> {} ({} channel, signature verified)",
                            current_version,
                            manifest.version,
                            unis_core::channel_slug(manifest.channel)
                        )?;
                        writeln!(io.output, "{}", manifest.release_notes)?;
                    }
                }
            }
            Ok(0)
        }
        Command::Owner {
            path,
            window,
            windows,
            json,
        } => {
            let chosen =
                usize::from(path.is_some()) + usize::from(window.is_some()) + usize::from(windows);
            if chosen != 1 {
                bail!("pass exactly one of --path, --window, or --windows");
            }
            if windows {
                let list = backend.list_owner_windows()?;
                if json {
                    serde_json::to_writer_pretty(&mut *io.output, &list)?;
                    writeln!(io.output)?;
                } else if list.is_empty() {
                    writeln!(io.output, "No open windows with a title.")?;
                } else {
                    for window in &list {
                        let process = window
                            .executable
                            .as_ref()
                            .map(|path| path.to_string_lossy().to_string())
                            .unwrap_or_else(|| "-".to_string());
                        let title = if window.title.is_empty() {
                            match window.class_name.as_deref() {
                                Some(class) => format!("(untitled) [{class}]"),
                                None => "(untitled)".to_string(),
                            }
                        } else {
                            window.title.clone()
                        };
                        writeln!(io.output, "{}\t{}\t{}", window.process_id, title, process)?;
                    }
                }
                return Ok(0);
            }
            let lookup = if let Some(path) = path {
                backend.lookup_owner_path(&path)?
            } else {
                let pid = window.unwrap_or_default();
                let list = backend.list_owner_windows()?;
                let Some(found) = list.into_iter().find(|window| window.process_id == pid) else {
                    bail!("no open window belongs to process {pid}");
                };
                backend.lookup_owner_window(&found)?
            };
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &lookup)?;
                writeln!(io.output)?;
            } else {
                write_owner_lookup(io.output, &lookup)?;
            }
            Ok(0)
        }
        Command::Info {
            target,
            footprint,
            json,
        } => {
            let apps = backend.list_installed()?;
            let app = resolve_target(&apps, &target)?;
            let enrichment = backend.enrich_app(app, footprint);
            let cohorts = unis_core::detect_install_cohorts(&apps);
            let cohort = cohorts.get(&app.id).cloned();
            if json {
                serde_json::to_writer_pretty(
                    &mut *io.output,
                    &serde_json::json!({
                        "app": app,
                        "enrichment": enrichment,
                        "cohort": cohort,
                    }),
                )?;
                writeln!(io.output)?;
            } else {
                writeln!(io.output, "Name: {}", app.name)?;
                writeln!(io.output, "ID: {}", app.id)?;
                writeln!(io.output, "Signature: {:?}", enrichment.signature_status)?;
                if let Some(modify) = &enrichment.modify_path {
                    writeln!(io.output, "Modify: {modify}")?;
                }
                if let Some(hint) = &enrichment.silent_hint {
                    writeln!(
                        io.output,
                        "Inferred silent ({}): {}",
                        hint.engine.display_name(),
                        hint.args_preview()
                    )?;
                }
                if let Some(broken) = &enrichment.broken {
                    writeln!(io.output, "Broken entry: {:?}", broken.reason)?;
                }
                if let Some(fp) = &enrichment.footprint {
                    writeln!(
                        io.output,
                        "Footprint: total={} bytes (program={}, user_data={}, cache_and_logs={})",
                        fp.total_bytes(),
                        fp.program_bytes,
                        fp.user_data_bytes,
                        fp.cache_and_logs_bytes
                    )?;
                }
                if let Some(c) = &cohort {
                    writeln!(
                        io.output,
                        "Install cohort ({:?}): {}",
                        c.clue,
                        c.related_app_ids.join(", ")
                    )?;
                }
            }
            Ok(0)
        }
        Command::Ecosystems { json } => {
            let items = backend.discover_ecosystems();
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &items)?;
                writeln!(io.output)?;
            } else if items.is_empty() {
                writeln!(io.output, "No external ecosystem apps discovered.")?;
            } else {
                for item in &items {
                    writeln!(
                        io.output,
                        "{:?}\t{}\t{}",
                        item.ecosystem,
                        item.name,
                        item.install_location.display()
                    )?;
                }
            }
            Ok(0)
        }
        Command::Exclusions { action, json } => {
            let mut settings = unis_app::load_ui_settings().unwrap_or_default();
            match action {
                ExclusionsAction::List => {}
                ExclusionsAction::AddPath { path } => {
                    settings.exclusions.paths.push(path);
                    settings = settings.normalized();
                    unis_app::save_ui_settings(&settings)?;
                }
                ExclusionsAction::AddRegistry { key } => {
                    settings.exclusions.registry_keys.push(key);
                    settings = settings.normalized();
                    unis_app::save_ui_settings(&settings)?;
                }
                ExclusionsAction::Clear => {
                    settings.exclusions = unis_core::LeftoverExclusions::default();
                    unis_app::save_ui_settings(&settings)?;
                }
            }
            if json {
                serde_json::to_writer_pretty(&mut *io.output, &settings.exclusions)?;
                writeln!(io.output)?;
            } else {
                writeln!(
                    io.output,
                    "Exclusions: {} path(s), {} registry key(s), {} app(s)",
                    settings.exclusions.paths.len(),
                    settings.exclusions.registry_keys.len(),
                    settings.exclusions.app_ids.len()
                )?;
            }
            Ok(0)
        }
    }
}

fn run_self_uninstall(
    backend: &dyn CliBackend,
    io: &mut CliIo<'_>,
    quiet: bool,
    yes: bool,
    dry_run: bool,
    json: bool,
) -> anyhow::Result<u32> {
    let uninstaller = backend.installed_inno_uninstaller();
    let installed = uninstaller.is_some();
    let uninstaller_label = uninstaller.as_ref().map(|path| path.display().to_string());

    if dry_run {
        if json {
            write_self_uninstall_output(
                io.output,
                &SelfUninstallOutput {
                    dry_run: true,
                    installed,
                    quiet,
                    cancelled: false,
                    uninstaller_started: false,
                    uninstaller: uninstaller_label,
                    cleanup: None,
                },
            )?;
        } else if let Some(path) = &uninstaller {
            writeln!(
                io.output,
                "Self-uninstall would start the Inno uninstaller: {}",
                path.display()
            )?;
            writeln!(
                io.output,
                "unis will remove program files and its uninstall entry, and clean its settings, cache, logs, and IPC files. Quarantine backups are preserved."
            )?;
            writeln!(io.output, "Dry run: nothing was changed.")?;
        } else {
            writeln!(
                io.output,
                "Self-uninstall would remove unis settings, cache, logs, and IPC files. Quarantine backups are preserved; delete the portable unis.exe manually."
            )?;
            writeln!(io.output, "Dry run: nothing was changed.")?;
        }
        return Ok(0);
    }

    if quiet {
        let report = backend.clean_self_data()?;
        if json {
            write_self_uninstall_output(
                io.output,
                &SelfUninstallOutput {
                    dry_run: false,
                    installed,
                    quiet: true,
                    cancelled: false,
                    uninstaller_started: false,
                    uninstaller: uninstaller_label,
                    cleanup: Some(SelfUninstallCleanupOutput::from(report)),
                },
            )?;
        }
        return Ok(0);
    }

    if !json {
        if let Some(path) = &uninstaller {
            writeln!(
                io.error,
                "Self-uninstall will start the Inno uninstaller: {}",
                path.display()
            )?;
            writeln!(
                io.error,
                "unis will remove program files and its uninstall entry, and clean its settings, cache, logs, and IPC files. Quarantine backups are preserved."
            )?;
        } else {
            writeln!(
                io.error,
                "This portable copy has no Inno uninstaller beside it. unis will remove its settings, cache, logs, and IPC files; quarantine backups are preserved. Delete unis.exe manually afterwards."
            )?;
        }
    }

    let prompt = if installed {
        "Start the unis uninstaller? [y/N] "
    } else {
        "Remove unis application data? [y/N] "
    };
    if !yes && !confirm(io, prompt)? {
        if json {
            write_self_uninstall_output(
                io.output,
                &SelfUninstallOutput {
                    dry_run: false,
                    installed,
                    quiet: false,
                    cancelled: true,
                    uninstaller_started: false,
                    uninstaller: uninstaller_label,
                    cleanup: None,
                },
            )?;
        } else {
            writeln!(io.output, "Self-uninstall cancelled.")?;
        }
        return Ok(EXIT_USER_CANCELLED);
    }

    if let Some(path) = &uninstaller {
        backend.launch_inno_uninstaller(path)?;
        if json {
            write_self_uninstall_output(
                io.output,
                &SelfUninstallOutput {
                    dry_run: false,
                    installed: true,
                    quiet: false,
                    cancelled: false,
                    uninstaller_started: true,
                    uninstaller: uninstaller_label,
                    cleanup: None,
                },
            )?;
        } else {
            writeln!(
                io.output,
                "Started the unis uninstaller. Quarantine backups are preserved."
            )?;
        }
        return Ok(0);
    }

    let report = backend.clean_self_data()?;
    if json {
        write_self_uninstall_output(
            io.output,
            &SelfUninstallOutput {
                dry_run: false,
                installed: false,
                quiet: false,
                cancelled: false,
                uninstaller_started: false,
                uninstaller: None,
                cleanup: Some(SelfUninstallCleanupOutput::from(report)),
            },
        )?;
    } else {
        write_self_uninstall_cleanup(io.output, report)?;
    }
    Ok(0)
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
    receipt: Option<&'a UninstallReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    leftovers: Option<UninstallLeftoversOutput<'a>>,
}

#[derive(Serialize)]
struct UninstallLeftoversOutput<'a> {
    preview: &'a LeftoverPreview,
    decisions: unis_core::CleanupDecisionGroups,
    selection: LeftoverSelectionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<&'a SnapshotDiff>,
}

#[derive(Serialize)]
struct SelfUninstallOutput {
    dry_run: bool,
    installed: bool,
    quiet: bool,
    cancelled: bool,
    uninstaller_started: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    uninstaller: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cleanup: Option<SelfUninstallCleanupOutput>,
}

#[derive(Serialize)]
struct SelfUninstallCleanupOutput {
    removed_settings: bool,
    removed_cache: bool,
    removed_logs: bool,
    removed_ipc: bool,
    removed_history: bool,
    preserved_backups: bool,
}

impl From<SelfUninstallReport> for SelfUninstallCleanupOutput {
    fn from(report: SelfUninstallReport) -> Self {
        Self {
            removed_settings: report.removed_settings,
            removed_cache: report.removed_cache,
            removed_logs: report.removed_logs,
            removed_ipc: report.removed_ipc,
            removed_history: report.removed_history,
            preserved_backups: report.preserved_backups,
        }
    }
}

fn write_self_uninstall_output(
    output: &mut dyn Write,
    value: &SelfUninstallOutput,
) -> anyhow::Result<()> {
    serde_json::to_writer_pretty(&mut *output, value)?;
    writeln!(output)?;
    Ok(())
}

fn write_self_uninstall_cleanup(
    output: &mut dyn Write,
    report: SelfUninstallReport,
) -> anyhow::Result<()> {
    let mut removed = Vec::new();
    if report.removed_settings {
        removed.push("settings");
    }
    if report.removed_cache {
        removed.push("cache");
    }
    if report.removed_logs {
        removed.push("logs");
    }
    if report.removed_ipc {
        removed.push("IPC files");
    }
    if report.removed_history {
        removed.push("history");
    }
    if removed.is_empty() {
        writeln!(output, "No unis application data was found to remove.")?;
    } else {
        writeln!(
            output,
            "Removed unis application data: {}.",
            removed.join(", ")
        )?;
    }
    if report.preserved_backups {
        writeln!(output, "Quarantine backups were preserved.")?;
    }
    writeln!(output, "Delete the portable unis.exe manually to finish.")?;
    Ok(())
}

fn write_result(
    io: &mut CliIo<'_>,
    json: bool,
    plan: &UninstallPlan,
    result: &UninstallResult,
    receipt: Option<&UninstallReceipt>,
    leftovers: Option<&LeftoverPreviewSession>,
) -> anyhow::Result<()> {
    if json {
        write_json_output(io.output, false, plan, Some(result), receipt, leftovers)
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
        if let Some(receipt) = receipt {
            write_uninstall_receipt(io.output, receipt)?;
        }
        Ok(())
    }
}

fn write_uninstall_receipt(
    output: &mut dyn Write,
    receipt: &UninstallReceipt,
) -> anyhow::Result<()> {
    let state = match receipt.verification.state {
        RemovalState::ConfirmedRemoved => "confirmed removed",
        RemovalState::RebootPending => "reboot pending",
        RemovalState::StillPresent => "still present",
        RemovalState::Unknown => "unknown",
    };
    let registration = match receipt.verification.registration_present {
        Some(true) => "present",
        Some(false) => "removed",
        None => "unknown",
    };
    let installation = match receipt.verification.installation_present {
        Some(true) => "present",
        Some(false) => "removed",
        None => "unknown",
    };
    writeln!(
        output,
        "Verification: {state} (registration: {registration}; installation: {installation})."
    )?;
    if let Some(backup_id) = &receipt.cleanup.backup_id {
        writeln!(
            output,
            "Quarantined: {} item(s) in backup {backup_id}.",
            receipt.cleanup.quarantined_targets
        )?;
    } else if receipt.cleanup.permanent_deleted_targets == 0 {
        writeln!(
            output,
            "Quarantine: no leftovers were quarantined during uninstall."
        )?;
    }
    for change in &receipt.irreversible_changes {
        match change {
            unis_core::IrreversibleChange::VendorUninstaller => {
                writeln!(
                    output,
                    "Irreversible: changes made by the vendor uninstaller are not rolled back by unis."
                )?;
            }
            unis_core::IrreversibleChange::PermanentCleanup { targets } => {
                writeln!(
                    output,
                    "Irreversible: {targets} item(s) were permanently deleted."
                )?;
            }
        }
    }
    Ok(())
}

fn write_json_output(
    output: &mut dyn Write,
    dry_run: bool,
    plan: &UninstallPlan,
    result: Option<&UninstallResult>,
    receipt: Option<&UninstallReceipt>,
    leftovers: Option<&LeftoverPreviewSession>,
) -> anyhow::Result<()> {
    let value = UninstallOutput {
        dry_run,
        plan,
        result,
        receipt,
        leftovers: leftovers.map(|session| UninstallLeftoversOutput {
            preview: session.preview(),
            decisions: session.preview().decision_groups(),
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
    decisions: unis_core::CleanupDecisionGroups,
    selection: LeftoverSelectionSummary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blocked_targets: Vec<TargetOccupancy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<&'a BackupManifest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted_targets: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped_targets: Option<usize>,
}

fn write_scan_output(
    output: &mut dyn Write,
    dry_run: bool,
    cancelled: bool,
    session: &LeftoverPreviewSession,
    blocked: &[TargetOccupancy],
    backup: Option<&BackupManifest>,
    deleted: Option<(usize, usize)>,
) -> anyhow::Result<()> {
    let decisions = session.preview().decision_groups();
    let value = ScanOutput {
        dry_run,
        cancelled,
        preview: session.preview(),
        decisions,
        selection: session.summary(),
        blocked_targets: blocked.to_vec(),
        backup,
        deleted_targets: deleted.map(|(deleted_targets, _)| deleted_targets),
        skipped_targets: deleted.map(|(_, skipped_targets)| skipped_targets),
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
    for section in preview.decision_groups().sections {
        let heading = match section.decision {
            unis_core::CleanupDecision::Recommended => "Recommended",
            unis_core::CleanupDecision::NeedsDecision => "Needs your decision",
            unis_core::CleanupDecision::Untouched => "Kept untouched",
        };
        writeln!(
            output,
            "{heading} ({} item(s), {}):",
            section.item_count,
            format_bytes(section.size_bytes)
        )?;
        for app in section.apps {
            let name = if app.app_name.is_empty() {
                "Unidentified app"
            } else {
                app.app_name.as_str()
            };
            writeln!(output, "  {name} ({} item(s)):", app.item_indices.len())?;
            writeln!(
                output,
                "    Evidence: {}",
                app.evidence
                    .iter()
                    .map(snake_label)
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
            writeln!(
                output,
                "    Possible impact: {}",
                app.possible_impacts
                    .iter()
                    .map(snake_label)
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
            for index in app.item_indices {
                let Some(item) = preview.items.get(index) else {
                    continue;
                };
                let marker = if !item.is_selectable() {
                    "[-]"
                } else if session.selection().is_selected(&item.key()) {
                    "[x]"
                } else {
                    "[ ]"
                };
                let mut line = format!("    {marker} {}", display_target(&item.target));
                if let Some(size) = item.size_bytes {
                    line.push_str(&format!(" ({})", format_bytes(size)));
                }
                line.push_str(&format!(
                    " - {} / {} - evidence: {}; impact: {}",
                    snake_label(&item.source),
                    snake_label(&item.reason),
                    snake_label(&item.ownership),
                    snake_label(&item.impact())
                ));
                writeln!(output, "{line}")?;
            }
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
    for (index, item) in plan.items.iter().enumerate() {
        let status = if item.exists { "exists" } else { "new" };
        writeln!(
            output,
            "  {}. [{status}] {}",
            index + 1,
            display_target(&item.target)
        )?;
    }
    Ok(())
}

fn select_restore_items(
    plan: &RestorePlan,
    requested: &[usize],
) -> anyhow::Result<Option<Vec<RestorePlanItem>>> {
    if requested.is_empty() {
        return Ok(None);
    }
    let mut chosen = vec![false; plan.items.len()];
    for &number in requested {
        let index = number
            .checked_sub(1)
            .filter(|&index| index < plan.items.len());
        let Some(index) = index else {
            bail!(
                "item {number} is out of range: backup {} has {} item(s)",
                plan.manifest.id,
                plan.items.len()
            );
        };
        chosen[index] = true;
    }
    Ok(Some(
        plan.items
            .iter()
            .zip(chosen)
            .filter(|(_, chosen)| *chosen)
            .map(|(item, _)| item.clone())
            .collect(),
    ))
}

fn cleanup_history_kind(
    preview: &LeftoverPreview,
    outcome: &CleanupOutcome,
) -> Option<HistoryKind> {
    let app_name = (preview.app_name != unis_core::GLOBAL_SCAN_APP_NAME
        && !preview.app_name.trim().is_empty())
    .then(|| preview.app_name.clone());
    match outcome {
        CleanupOutcome::Completed {
            manifest,
            skipped_targets,
            blocked_targets,
        } => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: Some(manifest.id.clone()),
            quarantined_targets: manifest.entries.len(),
            permanently_deleted_targets: 0,
            skipped_targets: *skipped_targets + blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        CleanupOutcome::Deleted {
            deleted_targets,
            skipped_targets,
            blocked_targets,
        } => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: *deleted_targets,
            skipped_targets: *skipped_targets + blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        CleanupOutcome::Blocked { blocked_targets } => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: 0,
            skipped_targets: blocked_targets.len(),
            cancelled: false,
            rolled_back: false,
        }),
        CleanupOutcome::Cancelled(cancellation) => Some(HistoryKind::Cleanup {
            app_name,
            backup_id: None,
            quarantined_targets: 0,
            permanently_deleted_targets: if cancellation.mode == CleanupMode::Permanent {
                cancellation.completed_targets
            } else {
                0
            },
            skipped_targets: 0,
            cancelled: true,
            rolled_back: cancellation.rolled_back,
        }),
        CleanupOutcome::NothingToDo => None,
    }
}

fn warn_history(io: &mut CliIo<'_>, result: Result<(), AppError>) -> anyhow::Result<()> {
    if let Err(error) = result {
        writeln!(
            io.error,
            "Warning: could not record operation history: {error}"
        )?;
    }
    Ok(())
}

fn write_history(output: &mut dyn Write, history: &OperationHistory) -> anyhow::Result<()> {
    if history.entries.is_empty() {
        writeln!(output, "No operations recorded.")?;
        return Ok(());
    }
    let offset = unis_app::local_utc_offset_seconds();
    for entry in &history.entries {
        writeln!(
            output,
            "{}\t{}",
            format_history_timestamp(entry.timestamp, offset),
            describe_history_kind(&entry.kind, offset),
        )?;
    }
    Ok(())
}

fn describe_history_kind(kind: &HistoryKind, offset: i64) -> String {
    match kind {
        HistoryKind::Uninstall {
            app_name,
            receipt,
            error,
            rechecked_at,
            ..
        } => {
            let status = match (receipt, error) {
                (Some(receipt), _) => match receipt.verification.state {
                    RemovalState::ConfirmedRemoved => "confirmed removed".to_string(),
                    RemovalState::RebootPending => "reboot pending".to_string(),
                    RemovalState::StillPresent => "still present".to_string(),
                    RemovalState::Unknown => "could not be checked".to_string(),
                },
                (None, Some(error)) => format!("failed: {error}"),
                (None, None) => "recorded".to_string(),
            };
            let mut line = format!("uninstall\t{app_name}\t{status}");
            if let Some(rechecked_at) = rechecked_at {
                line.push_str(&format!(
                    "\trechecked {}",
                    format_history_timestamp(*rechecked_at, offset)
                ));
            }
            line
        }
        HistoryKind::Cleanup {
            app_name,
            backup_id,
            quarantined_targets,
            permanently_deleted_targets,
            skipped_targets,
            cancelled,
            rolled_back,
        } => {
            let name = app_name.as_deref().unwrap_or("this PC");
            let mut parts = Vec::new();
            if *quarantined_targets > 0 {
                let backup = backup_id.as_deref().unwrap_or("unknown");
                parts.push(format!(
                    "quarantined {quarantined_targets} item(s) in backup {backup}"
                ));
            }
            if *permanently_deleted_targets > 0 {
                parts.push(format!(
                    "permanently deleted {permanently_deleted_targets} item(s)"
                ));
            }
            if *skipped_targets > 0 {
                parts.push(format!("skipped {skipped_targets}"));
            }
            if *cancelled {
                parts.push(
                    if *rolled_back {
                        "cancelled; rolled back"
                    } else {
                        "cancelled"
                    }
                    .to_string(),
                );
            }
            if parts.is_empty() {
                parts.push("nothing changed".to_string());
            }
            format!("cleanup\t{name}\t{}", parts.join(", "))
        }
        HistoryKind::Restore {
            backup_id,
            restored_targets,
            overwritten_targets,
            selected,
        } => {
            let mut line = format!(
                "restore\t{backup_id}\trestored {restored_targets} item(s), overwritten {overwritten_targets}"
            );
            if *selected {
                line.push_str(", selected items only");
            }
            line
        }
    }
}

fn write_owner_lookup(output: &mut dyn Write, lookup: &OwnershipLookup) -> anyhow::Result<()> {
    match &lookup.observation {
        OwnerObservation::Path {
            path,
            directory,
            pe_info,
        } => {
            writeln!(
                output,
                "Path: {} ({})",
                path.display(),
                if *directory { "folder" } else { "file" }
            )?;
            write_pe_info(output, pe_info.as_ref())?;
        }
        OwnerObservation::Shortcut { shortcut, pe_info } => {
            writeln!(output, "Shortcut: {}", shortcut.shortcut_path.display())?;
            match &shortcut.target_path {
                Some(target) if shortcut.target_exists => {
                    writeln!(output, "Target: {}", target.display())?;
                }
                Some(target) => {
                    writeln!(output, "Target: {} (missing)", target.display())?;
                }
                None => {
                    writeln!(output, "Target: (unresolved)")?;
                }
            }
            if let Some(args) = &shortcut.arguments {
                writeln!(output, "Arguments: {args}")?;
            }
            if let Some(dir) = &shortcut.working_dir {
                writeln!(output, "Working directory: {}", dir.display())?;
            }
            write_pe_info(output, pe_info.as_ref())?;
        }
        OwnerObservation::Window {
            title,
            process_id,
            executable,
            class_name,
            pe_info,
            parent_process,
            access_limited,
        } => {
            let process = executable
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("PID {process_id}"));
            let title_label = if title.is_empty() {
                "(untitled)"
            } else {
                title.as_str()
            };
            writeln!(output, "Window: {title_label} ({process})")?;
            if let Some(class) = class_name {
                writeln!(output, "Class: {class}")?;
            }
            if let Some(exe) = executable {
                writeln!(output, "Executable: {}", exe.display())?;
            } else if *access_limited {
                writeln!(output, "Executable: (access limited, PID {process_id})")?;
            }
            if let Some(parent) = parent_process {
                let parent_label = parent
                    .executable
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| format!("PID {}", parent.process_id));
                writeln!(
                    output,
                    "Parent process: {parent_label} (PID {})",
                    parent.process_id
                )?;
            }
            write_pe_info(output, pe_info.as_ref())?;
        }
    }
    if lookup.system_host {
        writeln!(
            output,
            "Note: This item belongs to a Windows system host or protected system directory and will not be scanned for cleanup."
        )?;
    }
    if lookup.matches.is_empty() {
        writeln!(output, "No installed app matches this item.")?;
    } else {
        writeln!(output, "Possible owners ({}):", lookup.matches.len())?;
        for found in &lookup.matches {
            let mut meta = Vec::new();
            if let Some(version) = found.version.as_deref().filter(|value| !value.is_empty()) {
                meta.push(version.to_string());
            }
            if let Some(publisher) = found.publisher.as_deref().filter(|value| !value.is_empty()) {
                meta.push(publisher.to_string());
            }
            let meta = if meta.is_empty() {
                String::new()
            } else {
                format!(" ({})", meta.join(", "))
            };
            writeln!(output, "  {}{meta}", found.app_name)?;
            writeln!(
                output,
                "    evidence: {} - {}",
                snake_label(&found.evidence),
                found.detail
            )?;
            writeln!(output, "    app id: {}", found.app_id)?;
        }
    }
    if lookup.confident().is_none()
        && let Some(orphan) = &lookup.orphan_name
    {
        writeln!(output, "Orphan candidate: {orphan}")?;
        writeln!(output, "  Review leftovers with: unis scan \"{orphan}\"")?;
    }
    Ok(())
}

fn write_pe_info(
    output: &mut dyn Write,
    pe: Option<&unis_core::PeVersionInfo>,
) -> anyhow::Result<()> {
    let Some(pe) = pe else {
        return Ok(());
    };
    let mut parts = Vec::new();
    if let Some(product) = &pe.product_name {
        parts.push(product.as_str());
    }
    if let Some(company) = &pe.company_name {
        parts.push(company.as_str());
    }
    if !parts.is_empty() {
        writeln!(output, "Product: {}", parts.join(" · "))?;
    }
    Ok(())
}

fn format_history_timestamp(unix_seconds: u64, utc_offset_seconds: i64) -> String {
    let shifted = unix_seconds as i64 + utc_offset_seconds;
    let days = shifted.div_euclid(86_400);
    let seconds_of_day = shifted.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = shifted_month + if shifted_month < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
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

fn write_blocked_targets(
    output: &mut dyn Write,
    blocked: &[TargetOccupancy],
) -> std::io::Result<()> {
    writeln!(
        output,
        "Skipped {} item(s) that are in use or could not be verified:",
        blocked.len()
    )?;
    for item in blocked {
        writeln!(
            output,
            "  {}: {}",
            display_target(&item.target),
            occupancy_blocked_reason(&item.state)
        )?;
    }
    Ok(())
}

fn occupancy_blocked_reason(state: &OccupancyState) -> String {
    match state {
        OccupancyState::Occupied {
            processes,
            directory_in_use,
        } => {
            if processes.is_empty() {
                if *directory_in_use {
                    "directory is in use".to_string()
                } else {
                    "in use".to_string()
                }
            } else {
                let names = processes
                    .iter()
                    .take(3)
                    .map(|process| {
                        if !process.app_name.trim().is_empty() {
                            format!("{} (PID {})", process.app_name.trim(), process.process_id)
                        } else if let Some(service) = process
                            .service_name
                            .as_deref()
                            .filter(|name| !name.trim().is_empty())
                        {
                            format!("{} (PID {})", service.trim(), process.process_id)
                        } else {
                            format!("PID {}", process.process_id)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("in use by {names}")
            }
        }
        OccupancyState::Unknown { reason } => {
            format!(
                "could not verify occupancy: {}",
                occupancy_reason_label(reason)
            )
        }
        OccupancyState::Free | OccupancyState::NotApplicable => "available".to_string(),
    }
}

fn occupancy_reason_label(reason: &OccupancyUnknownReason) -> String {
    match reason {
        OccupancyUnknownReason::InvalidPath => "invalid path".to_string(),
        OccupancyUnknownReason::ReparsePoint => "path contains a reparse point".to_string(),
        OccupancyUnknownReason::AccessDenied => "access denied".to_string(),
        OccupancyUnknownReason::IoError => "I/O error".to_string(),
        OccupancyUnknownReason::TooManyEntries => "directory has too many entries".to_string(),
        OccupancyUnknownReason::TooDeep => "directory is nested too deeply".to_string(),
        OccupancyUnknownReason::TimedOut => "check timed out".to_string(),
        OccupancyUnknownReason::QueryFailed { code } => {
            format!("system query failed (code {code})")
        }
        OccupancyUnknownReason::NotChecked => "check was not completed".to_string(),
        OccupancyUnknownReason::Unsupported => "unsupported".to_string(),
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

    fn parse_command(args: &[&str]) -> Command {
        parse(args).command.expect("subcommand")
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

        fn scan_path(&self, path: &str) -> Result<LeftoverPreviewSession, AppError> {
            let report = unis_core::LeftoverReport {
                app_id: format!("assoc:{}", path.to_lowercase()),
                app_name: "Contoso Editor".to_string(),
                items: vec![unis_core::ClassifiedLeftover {
                    candidate: unis_core::LeftoverCandidate::filesystem(
                        r"C:\Program Files\Contoso",
                        unis_core::LeftoverSource::InstallLocation,
                        unis_core::OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(2048),
                }],
                diff: None,
            };
            Ok(LeftoverPreviewSession::from_report(&report))
        }

        fn clean(
            &self,
            _session: &LeftoverPreviewSession,
            _mode: CleanupMode,
        ) -> Result<CleanupOutcome, AppError> {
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
            parse_command(&["list", "--json"]),
            Command::List {
                json: true,
                all: false
            }
        ));
        assert!(matches!(
            parse_command(&["list", "--all"]),
            Command::List {
                json: false,
                all: true
            }
        ));
    }

    #[test]
    fn parses_uninstall_contract_flags() {
        match parse_command(&[
            "uninstall",
            "Contoso App",
            "--silent",
            "--yes",
            "--dry-run",
            "--json",
            "--timeout",
            "12",
        ]) {
            Command::Uninstall {
                target,
                silent,
                yes,
                dry_run,
                json,
                timeout,
                ..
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

    fn global_preview_session() -> LeftoverPreviewSession {
        LeftoverPreviewSession::from_report(&LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: vec![classified(
                fs(r"C:\Program Files\OldApp"),
                LeftoverClass::NeedsReview,
                LeftoverSource::InstallLocation,
                OwnershipEvidence::NameMatch,
                LeftoverReason::NameMatchRequiresReview,
                Some(128),
            )],
            diff: None,
        })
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
        outcome: RefCell<CleanupOutcome>,
        scanned: RefCell<Vec<String>>,
        cleaned: RefCell<Vec<LeftoverPreviewSession>>,
        modes: RefCell<Vec<CleanupMode>>,
        restored: RefCell<Vec<(String, bool)>>,
        restore_selected_calls: RefCell<Vec<(String, Vec<LeftoverTarget>, bool)>>,
        history: RefCell<OperationHistory>,
        recorded: RefCell<Vec<HistoryKind>>,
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
                outcome: RefCell::new(CleanupOutcome::Completed {
                    manifest: manifest.clone(),
                    skipped_targets: 0,
                    blocked_targets: Vec::new(),
                }),
                scanned: RefCell::new(Vec::new()),
                cleaned: RefCell::new(Vec::new()),
                modes: RefCell::new(Vec::new()),
                restored: RefCell::new(Vec::new()),
                restore_selected_calls: RefCell::new(Vec::new()),
                history: RefCell::new(OperationHistory::default()),
                recorded: RefCell::new(Vec::new()),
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
            self.scanned.borrow_mut().push(format!("scan:{_target}"));
            Ok(self.session.clone())
        }

        fn scan_global(&self) -> Result<LeftoverPreviewSession, AppError> {
            self.scanned.borrow_mut().push("scan_global".to_string());
            Ok(self.session.clone())
        }

        fn clean(
            &self,
            session: &LeftoverPreviewSession,
            mode: CleanupMode,
        ) -> Result<CleanupOutcome, AppError> {
            self.cleaned.borrow_mut().push(session.clone());
            self.modes.borrow_mut().push(mode);
            Ok(self.outcome.borrow().clone())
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

        fn restore_selected(
            &self,
            backup_id: &str,
            targets: &[LeftoverTarget],
            overwrite_existing: bool,
        ) -> Result<RestoreReport, AppError> {
            self.restore_selected_calls.borrow_mut().push((
                backup_id.to_string(),
                targets.to_vec(),
                overwrite_existing,
            ));
            let overwritten = targets
                .iter()
                .filter(|target| {
                    self.plan
                        .items
                        .iter()
                        .any(|item| item.exists && &item.target == *target)
                })
                .count();
            Ok(RestoreReport {
                backup_id: backup_id.to_string(),
                restored_count: targets.len(),
                overwritten_count: overwritten,
            })
        }

        fn history(&self) -> Result<OperationHistory, AppError> {
            Ok(self.history.borrow().clone())
        }

        fn record_history(&self, kind: HistoryKind) -> Result<(), AppError> {
            self.recorded.borrow_mut().push(kind.clone());
            let mut history = self.history.borrow_mut();
            let timestamp = 1_700_000_000 + history.entries.len() as u64;
            history.push(timestamp, kind);
            Ok(())
        }
    }

    #[test]
    fn parses_scan_and_restore_contract_flags() {
        match parse_command(&[
            "scan",
            "Contoso App",
            "--include-review",
            "--no-backup",
            "--yes",
            "--dry-run",
            "--json",
        ]) {
            Command::Scan {
                target,
                global,
                path,
                include_review,
                yes,
                no_backup,
                dry_run,
                json,
            } => {
                assert_eq!(target.as_deref(), Some("Contoso App"));
                assert!(!global);
                assert!(path.is_none());
                assert!(include_review);
                assert!(yes);
                assert!(no_backup);
                assert!(dry_run);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        match parse_command(&["scan", "--global", "--include-review"]) {
            Command::Scan {
                target,
                global,
                include_review,
                ..
            } => {
                assert!(target.is_none());
                assert!(global);
                assert!(include_review);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(Cli::try_parse_from(["unis", "scan"]).is_ok());
        assert!(Cli::try_parse_from(["unis", "scan", "Contoso App", "--global"]).is_err());
        match parse_command(&[
            "restore",
            "1700000000-contoso",
            "--overwrite",
            "--dry-run",
            "--json",
        ]) {
            Command::Restore {
                backup_id,
                overwrite,
                item,
                dry_run,
                json,
            } => {
                assert_eq!(backup_id, "1700000000-contoso");
                assert!(overwrite);
                assert!(item.is_empty());
                assert!(dry_run);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        match parse_command(&[
            "restore",
            "1700000000-contoso",
            "--item",
            "2",
            "--item",
            "1",
        ]) {
            Command::Restore { item, .. } => assert_eq!(item, vec![2, 1]),
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(Cli::try_parse_from(["unis", "restore", "id", "--item", "zero"]).is_err());
        assert!(matches!(
            parse_command(&["history", "--json"]),
            Command::History { json: true }
        ));
        assert!(matches!(
            parse_command(&["history"]),
            Command::History { json: false }
        ));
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
        assert_eq!(value["decisions"]["sections"][0]["decision"], "recommended");
        assert_eq!(
            value["decisions"]["sections"][0]["apps"][0]["app_name"],
            "Contoso Editor"
        );
        assert!(
            value["decisions"]["sections"][0]["apps"][0]["evidence"]
                .as_array()
                .expect("evidence")
                .contains(&serde_json::json!("registered_install_location"))
        );
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn scan_human_dry_run_groups_items_without_changes() {
        let backend = FakeServiceBackend::new();
        let (result, output, error) =
            execute(&["scan", "Contoso App", "--dry-run"], &backend, "", false);

        assert_eq!(result.expect("exit code"), 0);
        assert!(error.is_empty());
        assert!(output.contains("Recommended (2 item(s), 1.5 KB):"));
        assert!(output.contains("Needs your decision (1 item(s), 256 B):"));
        assert!(output.contains("Kept untouched (1 item(s), 64 B):"));
        assert!(output.contains("Contoso Editor (2 item(s)):"));
        assert!(
            output.contains("Evidence: registered_install_location, registered_uninstall_entry")
        );
        assert!(output.contains("Possible impact: install_files, uninstall_registration"));
        assert!(output.contains("evidence: registered_install_location; impact: install_files"));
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
        assert_eq!(*backend.modes.borrow(), vec![CleanupMode::Backup]);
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
    fn scan_reports_nothing_to_do_when_selected_leftovers_are_gone() {
        let backend = FakeServiceBackend::new();
        *backend.outcome.borrow_mut() = CleanupOutcome::NothingToDo;

        let (result, output, _) = execute(&["scan", "Contoso App", "--yes"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Nothing was cleaned: the selected leftovers no longer exist."));

        let (result, output, _) = execute(
            &["scan", "Contoso App", "--yes", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], false);
        assert_eq!(value["cancelled"], false);
        assert!(value.get("backup").is_none());
        assert_eq!(backend.cleaned.borrow().len(), 2);
    }

    #[test]
    fn scan_reports_targets_skipped_after_they_disappeared() {
        let backend = FakeServiceBackend::new();
        *backend.outcome.borrow_mut() = CleanupOutcome::Completed {
            manifest: backend.manifest.clone(),
            skipped_targets: 1,
            blocked_targets: Vec::new(),
        };

        let (result, output, _) = execute(&["scan", "Contoso App", "--yes"], &backend, "", false);

        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Cleaned 1 item(s) into backup 1700000000-contoso"));
        assert!(output.contains("Skipped 1 selected item(s) that no longer exist."));
    }

    #[test]
    fn scan_reports_occupancy_blocked_targets_and_continues() {
        let backend = FakeServiceBackend::new();
        let blocked = vec![TargetOccupancy {
            target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso\blocked")),
            state: OccupancyState::Unknown {
                reason: OccupancyUnknownReason::AccessDenied,
            },
        }];
        *backend.outcome.borrow_mut() = CleanupOutcome::Completed {
            manifest: backend.manifest.clone(),
            skipped_targets: 0,
            blocked_targets: blocked,
        };

        let (result, output, _) = execute(&["scan", "Contoso App", "--yes"], &backend, "", false);

        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Cleaned 1 item(s) into backup 1700000000-contoso"));
        assert!(output.contains("Skipped 1 item(s) that are in use or could not be verified:"));
        assert!(
            output.contains(
                r"C:\Program Files\Contoso\blocked: could not verify occupancy: access denied"
            ),
            "{output}"
        );
    }

    #[test]
    fn scan_reports_blocked_cleanup_in_json_without_claiming_changes() {
        let backend = FakeServiceBackend::new();
        let blocked = vec![TargetOccupancy {
            target: LeftoverTarget::FileSystem(PathBuf::from(r"C:\Program Files\Contoso\blocked")),
            state: OccupancyState::Unknown {
                reason: OccupancyUnknownReason::AccessDenied,
            },
        }];
        *backend.outcome.borrow_mut() = CleanupOutcome::Blocked {
            blocked_targets: blocked,
        };

        let (result, output, _) = execute(
            &["scan", "Contoso App", "--yes", "--json"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json output");
        assert!(value.get("backup").is_none());
        assert!(value.get("deleted_targets").is_none());
        let blocked = value["blocked_targets"]
            .as_array()
            .expect("blocked targets");
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0]["state"]["state"], "unknown");
        assert_eq!(blocked[0]["state"]["reason"], "access_denied");
    }

    #[test]
    fn scan_no_backup_permanently_deletes_without_a_manifest() {
        let backend = FakeServiceBackend::new();
        *backend.outcome.borrow_mut() = CleanupOutcome::Deleted {
            deleted_targets: 2,
            skipped_targets: 1,
            blocked_targets: Vec::new(),
        };

        let (result, output, _) = execute(
            &["scan", "Contoso App", "--no-backup", "--yes"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Permanently deleted 2 item(s) without creating a backup."));
        assert!(output.contains("Skipped 1 selected item(s) that no longer exist."));
        assert_eq!(*backend.modes.borrow(), vec![CleanupMode::Permanent]);

        let (result, output, _) = execute(
            &["scan", "Contoso App", "--no-backup", "--yes", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["deleted_targets"], 2);
        assert_eq!(value["skipped_targets"], 1);
        assert!(value.get("backup").is_none());
        assert_eq!(
            *backend.modes.borrow(),
            vec![CleanupMode::Permanent, CleanupMode::Permanent]
        );
    }

    #[test]
    fn scan_no_backup_dry_run_explains_the_permanent_mode() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &["scan", "Contoso App", "--no-backup", "--dry-run"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains(
            "Dry run: selected leftovers would be permanently deleted without creating a backup."
        ));
        assert!(backend.cleaned.borrow().is_empty());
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
    fn scan_global_uses_global_backend_and_requires_explicit_review_selection() {
        let mut backend = FakeServiceBackend::new();
        backend.session = global_preview_session();

        let (result, output, _) = execute(&["scan", "--global", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.scanned.borrow(), vec!["scan_global".to_string()]);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["preview"]["app_id"], "global");
        assert_eq!(value["preview"]["app_name"], "Global scan");
        assert_eq!(value["selection"]["selected_count"], 0);
        assert!(backend.cleaned.borrow().is_empty());

        let (result, output, _) = execute(&["scan", "--global"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("--include-review"));
        assert!(backend.cleaned.borrow().is_empty());

        let (result, output, _) = execute(
            &[
                "scan",
                "--global",
                "--include-review",
                "--dry-run",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["selection"]["selected_count"], 1);
        assert_eq!(value["dry_run"], true);
        assert!(backend.cleaned.borrow().is_empty());
    }

    #[test]
    fn scan_global_reports_empty_result_and_requires_target_without_flag() {
        let mut backend = FakeServiceBackend::new();
        backend.session = LeftoverPreviewSession::from_report(&LeftoverReport {
            app_id: unis_core::GLOBAL_SCAN_APP_ID.to_string(),
            app_name: unis_core::GLOBAL_SCAN_APP_NAME.to_string(),
            items: Vec::new(),
            diff: None,
        });

        let (result, output, error) = execute(&["scan", "--global"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(
            output.contains("No leftovers found for this PC."),
            "{output}"
        );
        assert!(error.contains("Global scan"), "{error}");

        let (result, _, _) = execute(&["scan"], &backend, "", false);
        let message = result.expect_err("missing target").to_string();
        assert!(message.contains("--global"), "{message}");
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

    #[test]
    fn restore_records_history_for_full_and_selected_restores() {
        let backend = FakeServiceBackend::new();
        let (result, _, _) = execute(
            &["restore", "1700000000-contoso", "--overwrite", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(backend.restore_selected_calls.borrow().is_empty());
        let recorded = backend.recorded.borrow();
        assert_eq!(recorded.len(), 1);
        match &recorded[0] {
            HistoryKind::Restore {
                backup_id,
                restored_targets,
                overwritten_targets,
                selected,
            } => {
                assert_eq!(backup_id, "1700000000-contoso");
                assert_eq!(*restored_targets, 2);
                assert_eq!(*overwritten_targets, 1);
                assert!(!selected);
            }
            other => panic!("unexpected history: {other:?}"),
        }
    }

    #[test]
    fn restore_selected_items_only_restores_requested_targets() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(
            &[
                "restore",
                "1700000000-contoso",
                "--item",
                "2",
                "--dry-run",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["plan"]["items"].as_array().expect("items").len(), 1);
        assert_eq!(value["plan"]["items"][0]["exists"], false);
        assert!(backend.restore_selected_calls.borrow().is_empty());
        assert!(backend.recorded.borrow().is_empty());

        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--item", "2", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        {
            let calls = backend.restore_selected_calls.borrow();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "1700000000-contoso");
            assert_eq!(calls[0].1, vec![registry_key()]);
            assert!(!calls[0].2);
        }
        assert!(backend.restored.borrow().is_empty());
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["restored_count"], 1);
        assert_eq!(value["result"]["overwritten_count"], 0);
        match &backend.recorded.borrow()[0] {
            HistoryKind::Restore {
                restored_targets,
                overwritten_targets,
                selected,
                ..
            } => {
                assert_eq!(*restored_targets, 1);
                assert_eq!(*overwritten_targets, 0);
                assert!(*selected);
            }
            other => panic!("unexpected history: {other:?}"),
        }

        let (result, output, _) = execute(
            &["restore", "1700000000-contoso", "--item", "1", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), EXIT_RESTORE_CONFLICT);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["plan"]["items"].as_array().expect("items").len(), 1);
        assert_eq!(backend.restore_selected_calls.borrow().len(), 1);

        let (result, output, _) = execute(
            &[
                "restore",
                "1700000000-contoso",
                "--item",
                "1",
                "--overwrite",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let calls = backend.restore_selected_calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].1, vec![fs(r"C:\Program Files\Contoso")]);
        assert!(calls[1].2);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["result"]["overwritten_count"], 1);
        assert_eq!(backend.recorded.borrow().len(), 2);
    }

    #[test]
    fn restore_selected_rejects_out_of_range_and_deduplicates_items() {
        let backend = FakeServiceBackend::new();
        for bad in ["0", "3"] {
            let (result, _, _) = execute(
                &["restore", "1700000000-contoso", "--item", bad, "--json"],
                &backend,
                "",
                false,
            );
            let message = result.expect_err("out of range").to_string();
            assert!(message.contains("out of range"), "{message}");
        }
        assert!(backend.restore_selected_calls.borrow().is_empty());
        assert!(backend.recorded.borrow().is_empty());

        let (result, _, _) = execute(
            &[
                "restore",
                "1700000000-contoso",
                "--item",
                "2",
                "--item",
                "2",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let calls = backend.restore_selected_calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, vec![registry_key()]);
    }

    #[test]
    fn scan_records_cleanup_outcomes_only_after_changes() {
        let backend = FakeServiceBackend::new();
        let (result, _, _) = execute(&["scan", "Contoso App", "--dry-run"], &backend, "", false);
        assert_eq!(result.expect("dry run"), 0);
        let (result, _, _) = execute(&["scan", "Contoso App", "--json"], &backend, "n\n", true);
        assert_eq!(result.expect("decline"), EXIT_USER_CANCELLED);
        assert!(backend.recorded.borrow().is_empty());

        let (result, _, _) = execute(
            &["scan", "Contoso App", "--yes", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        {
            let recorded = backend.recorded.borrow();
            assert_eq!(recorded.len(), 1);
            match &recorded[0] {
                HistoryKind::Cleanup {
                    app_name,
                    backup_id,
                    quarantined_targets,
                    permanently_deleted_targets,
                    skipped_targets,
                    cancelled,
                    rolled_back,
                } => {
                    assert_eq!(app_name.as_deref(), Some("Contoso Editor"));
                    assert_eq!(backup_id.as_deref(), Some("1700000000-contoso"));
                    assert_eq!(*quarantined_targets, 1);
                    assert_eq!(*permanently_deleted_targets, 0);
                    assert_eq!(*skipped_targets, 0);
                    assert!(!cancelled);
                    assert!(!rolled_back);
                }
                other => panic!("unexpected history: {other:?}"),
            }
        }

        *backend.outcome.borrow_mut() = CleanupOutcome::Deleted {
            deleted_targets: 2,
            skipped_targets: 1,
            blocked_targets: Vec::new(),
        };
        let (result, _, _) = execute(
            &["scan", "Contoso App", "--no-backup", "--yes", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        match &backend.recorded.borrow()[1] {
            HistoryKind::Cleanup {
                backup_id,
                quarantined_targets,
                permanently_deleted_targets,
                skipped_targets,
                cancelled,
                ..
            } => {
                assert!(backup_id.is_none());
                assert_eq!(*quarantined_targets, 0);
                assert_eq!(*permanently_deleted_targets, 2);
                assert_eq!(*skipped_targets, 1);
                assert!(!cancelled);
            }
            other => panic!("unexpected history: {other:?}"),
        }

        *backend.outcome.borrow_mut() = CleanupOutcome::NothingToDo;
        let (result, _, _) = execute(&["scan", "Contoso App", "--yes"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(backend.recorded.borrow().len(), 2);
    }

    #[test]
    fn history_lists_recorded_outcomes_and_json() {
        let backend = FakeServiceBackend::new();
        let (result, output, _) = execute(&["history"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("No operations recorded."));
        let (result, output, _) = execute(&["history", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["version"], 1);
        assert_eq!(value["entries"].as_array().expect("entries").len(), 0);

        {
            let mut history = backend.history.borrow_mut();
            history.push(
                1_700_000_000,
                HistoryKind::Cleanup {
                    app_name: Some("Contoso Editor".to_string()),
                    backup_id: Some("1700000000-contoso".to_string()),
                    quarantined_targets: 2,
                    permanently_deleted_targets: 0,
                    skipped_targets: 1,
                    cancelled: false,
                    rolled_back: false,
                },
            );
            history.push(
                1_700_000_100,
                HistoryKind::Restore {
                    backup_id: "1700000000-contoso".to_string(),
                    restored_targets: 1,
                    overwritten_targets: 0,
                    selected: true,
                },
            );
        }

        let (result, output, _) = execute(&["history"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains(
                "restore\t1700000000-contoso\trestored 1 item(s), overwritten 0, selected items only"
            ),
            "{output}"
        );
        assert!(
            lines[1].contains(
                "cleanup\tContoso Editor\tquarantined 2 item(s) in backup 1700000000-contoso, skipped 1"
            ),
            "{output}"
        );

        let (result, output, _) = execute(&["history", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["entries"].as_array().expect("entries").len(), 2);
        assert_eq!(value["entries"][0]["kind"], "restore");
        assert_eq!(value["entries"][0]["selected"], true);
        assert_eq!(value["entries"][1]["kind"], "cleanup");
        assert_eq!(value["entries"][1]["quarantined_targets"], 2);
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
        recorded: Rc<RefCell<Vec<HistoryKind>>>,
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
                recorded: Rc::new(RefCell::new(Vec::new())),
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

        fn scan_path(&self, path: &str) -> Result<LeftoverPreviewSession, AppError> {
            let report = unis_core::LeftoverReport {
                app_id: format!("assoc:{}", path.to_lowercase()),
                app_name: "Contoso Editor".to_string(),
                items: vec![unis_core::ClassifiedLeftover {
                    candidate: unis_core::LeftoverCandidate::filesystem(
                        r"C:\Program Files\Contoso",
                        unis_core::LeftoverSource::InstallLocation,
                        unis_core::OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(2048),
                }],
                diff: None,
            };
            Ok(LeftoverPreviewSession::from_report(&report))
        }

        fn clean(
            &self,
            _session: &LeftoverPreviewSession,
            _mode: CleanupMode,
        ) -> Result<CleanupOutcome, AppError> {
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

        fn record_history(&self, kind: HistoryKind) -> Result<(), AppError> {
            self.recorded.borrow_mut().push(kind);
            Ok(())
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
        assert_eq!(value["receipt"]["verification"]["state"], "still_present");
        assert_eq!(
            value["receipt"]["irreversible_changes"][0]["kind"],
            "vendor_uninstaller"
        );
        assert!(value["receipt"]["cleanup"]["backup_id"].is_null());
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
    fn uninstall_records_a_receipt_entry_in_history() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let backend = FlowBackend::new(
            events,
            0,
            Some(baseline_session()),
            preview_session_with_diff(),
        );

        let (result, _, _) = execute(
            &["uninstall", "Contoso App", "--silent", "--yes"],
            &backend,
            "",
            false,
        );

        assert_eq!(result.expect("exit code"), 0);
        let recorded = backend.recorded.borrow();
        assert_eq!(recorded.len(), 1);
        match &recorded[0] {
            HistoryKind::Uninstall {
                app_id,
                app_name,
                receipt,
                error,
                rechecked_at,
            } => {
                assert_eq!(app_id, "registry:hkcu:64:Contoso");
                assert_eq!(app_name, "Contoso App");
                let receipt = receipt.as_ref().expect("receipt");
                assert_eq!(receipt.verification.state, RemovalState::StillPresent);
                assert!(error.is_none());
                assert!(rechecked_at.is_none());
            }
            other => panic!("unexpected history: {other:?}"),
        }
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
        assert!(output.contains("Verification: still present"));
        assert!(output.contains("no leftovers were quarantined during uninstall"));
        assert!(output.contains("not rolled back by unis"));
        assert!(output.contains("compared with the pre-uninstall snapshot"));
        assert!(output.contains("Recommended (2 item(s), 1.5 KB):"));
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

    struct FakeSelfUninstallBackend {
        uninstaller: Option<PathBuf>,
        cleanup: Result<SelfUninstallReport, PlatformError>,
        cleaned: RefCell<usize>,
        launched: RefCell<Vec<PathBuf>>,
        runner: FakeRunner,
        elevation: FakeElevation,
    }

    impl FakeSelfUninstallBackend {
        fn portable() -> Self {
            Self {
                uninstaller: None,
                cleanup: Ok(SelfUninstallReport {
                    removed_settings: true,
                    removed_cache: true,
                    removed_logs: true,
                    removed_ipc: true,
                    removed_history: true,
                    preserved_backups: true,
                }),
                cleaned: RefCell::new(0),
                launched: RefCell::new(Vec::new()),
                runner: FakeRunner::exited(0),
                elevation: FakeElevation {
                    result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
                    calls: RefCell::new(Vec::new()),
                },
            }
        }

        fn installed(uninstaller: &str) -> Self {
            Self {
                uninstaller: Some(PathBuf::from(uninstaller)),
                ..Self::portable()
            }
        }

        fn failing() -> Self {
            Self {
                cleanup: Err(PlatformError::SelfUninstallIo),
                ..Self::portable()
            }
        }
    }

    impl CliBackend for FakeSelfUninstallBackend {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn runner(&self) -> &dyn ProcessRunner {
            &self.runner
        }

        fn elevation(&self) -> &dyn ElevationBroker {
            &self.elevation
        }

        fn scan(&self, _target: &str) -> Result<LeftoverPreviewSession, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn scan_path(&self, path: &str) -> Result<LeftoverPreviewSession, AppError> {
            let report = unis_core::LeftoverReport {
                app_id: format!("assoc:{}", path.to_lowercase()),
                app_name: "Contoso Editor".to_string(),
                items: vec![unis_core::ClassifiedLeftover {
                    candidate: unis_core::LeftoverCandidate::filesystem(
                        r"C:\Program Files\Contoso",
                        unis_core::LeftoverSource::InstallLocation,
                        unis_core::OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(2048),
                }],
                diff: None,
            };
            Ok(LeftoverPreviewSession::from_report(&report))
        }

        fn clean(
            &self,
            _session: &LeftoverPreviewSession,
            _mode: CleanupMode,
        ) -> Result<CleanupOutcome, AppError> {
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

        fn clean_self_data(&self) -> Result<SelfUninstallReport, AppError> {
            *self.cleaned.borrow_mut() += 1;
            self.cleanup.clone().map_err(AppError::Platform)
        }

        fn installed_inno_uninstaller(&self) -> Option<PathBuf> {
            self.uninstaller.clone()
        }

        fn launch_inno_uninstaller(&self, program: &Path) -> Result<(), AppError> {
            self.launched.borrow_mut().push(program.to_path_buf());
            Ok(())
        }
    }

    #[test]
    fn parses_self_uninstall_flags() {
        let cli = parse(&["--uninstall", "--quiet", "--yes", "--dry-run", "--json"]);
        assert!(cli.self_uninstall);
        assert!(cli.quiet);
        assert!(cli.yes);
        assert!(cli.dry_run);
        assert!(cli.json);
        assert!(cli.command.is_none());

        let cli = parse(&["uninstall", "Contoso App", "--yes"]);
        assert!(!cli.self_uninstall);
        assert!(!cli.quiet);
        assert!(matches!(cli.command, Some(Command::Uninstall { .. })));

        assert!(Cli::try_parse_from(["unis", "--quiet"]).is_err());
        assert!(Cli::try_parse_from(["unis", "--yes"]).is_err());
        assert!(Cli::try_parse_from(["unis", "--uninstall", "list"]).is_err());
        assert!(Cli::try_parse_from(["unis", "--yes", "list"]).is_err());
    }

    #[test]
    fn self_uninstall_dry_run_reports_modes_without_changes() {
        let backend = FakeSelfUninstallBackend::portable();
        let (result, output, _) = execute(&["--uninstall", "--dry-run"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("delete the portable unis.exe manually"));
        assert!(output.contains("Dry run: nothing was changed."));
        assert_eq!(*backend.cleaned.borrow(), 0);
        assert!(backend.launched.borrow().is_empty());

        let backend = FakeSelfUninstallBackend::portable();
        let (result, output, _) =
            execute(&["--uninstall", "--dry-run", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["installed"], false);
        assert_eq!(value["quiet"], false);
        assert_eq!(value["cancelled"], false);
        assert_eq!(value["uninstaller_started"], false);
        assert!(value.get("uninstaller").is_none());
        assert!(value.get("cleanup").is_none());
        assert_eq!(*backend.cleaned.borrow(), 0);

        let uninstaller = r"C:\Program Files\unis\unins000.exe";
        let backend = FakeSelfUninstallBackend::installed(uninstaller);
        let (result, output, _) = execute(&["--uninstall", "--dry-run"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Self-uninstall would start the Inno uninstaller"));
        assert!(output.contains(uninstaller));
        assert!(output.contains("Quarantine backups are preserved."));
        assert_eq!(*backend.cleaned.borrow(), 0);
        assert!(backend.launched.borrow().is_empty());
    }

    #[test]
    fn self_uninstall_installed_starts_inno_only_after_confirmation() {
        let uninstaller = r"C:\Program Files\unis\unins000.exe";
        let backend = FakeSelfUninstallBackend::installed(uninstaller);
        let (result, _, _) = execute(&["--uninstall"], &backend, "", false);
        assert!(result.is_err());
        assert_eq!(*backend.cleaned.borrow(), 0);
        assert!(backend.launched.borrow().is_empty());

        let (result, output, error) = execute(&["--uninstall", "--json"], &backend, "n\n", true);
        assert_eq!(result.expect("exit code"), EXIT_USER_CANCELLED);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["cancelled"], true);
        assert_eq!(value["uninstaller_started"], false);
        assert_eq!(value["installed"], true);
        assert!(error.contains("Start the unis uninstaller?"));
        assert!(backend.launched.borrow().is_empty());

        let (result, output, error) = execute(&["--uninstall"], &backend, "yes\n", true);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.launched.borrow(), vec![PathBuf::from(uninstaller)]);
        assert_eq!(*backend.cleaned.borrow(), 0);
        assert!(output.contains("Started the unis uninstaller."));
        assert!(error.contains("Self-uninstall will start the Inno uninstaller"));

        let backend = FakeSelfUninstallBackend::installed(uninstaller);
        let (result, output, _) = execute(&["--uninstall", "--yes", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.launched.borrow(), vec![PathBuf::from(uninstaller)]);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["installed"], true);
        assert_eq!(value["uninstaller_started"], true);
        assert_eq!(value["uninstaller"], uninstaller);
        assert_eq!(value["cancelled"], false);
        assert!(value.get("cleanup").is_none());
    }

    #[test]
    fn self_uninstall_portable_cleans_own_data_and_reports_backups() {
        let backend = FakeSelfUninstallBackend::portable();
        let (result, output, error) = execute(&["--uninstall", "--yes"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.cleaned.borrow(), 1);
        assert!(backend.launched.borrow().is_empty());
        assert!(error.contains("Delete unis.exe manually"));
        assert!(
            output.contains(
                "Removed unis application data: settings, cache, logs, IPC files, history."
            )
        );
        assert!(output.contains("Quarantine backups were preserved."));
        assert!(output.contains("Delete the portable unis.exe manually to finish."));

        let backend = FakeSelfUninstallBackend::portable();
        let (result, _, _) = execute(&["--uninstall"], &backend, "y\n", true);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.cleaned.borrow(), 1);

        let backend = FakeSelfUninstallBackend::portable();
        let (result, output, error) =
            execute(&["--uninstall", "--yes", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.cleaned.borrow(), 1);
        assert!(error.is_empty());
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["installed"], false);
        assert_eq!(value["quiet"], false);
        assert_eq!(value["cancelled"], false);
        assert_eq!(value["uninstaller_started"], false);
        assert_eq!(value["cleanup"]["removed_settings"], true);
        assert_eq!(value["cleanup"]["removed_cache"], true);
        assert_eq!(value["cleanup"]["removed_logs"], true);
        assert_eq!(value["cleanup"]["removed_ipc"], true);
        assert_eq!(value["cleanup"]["removed_history"], true);
        assert_eq!(value["cleanup"]["preserved_backups"], true);
    }

    #[test]
    fn self_uninstall_quiet_cleans_without_prompt_or_launch() {
        let uninstaller = r"C:\Program Files\unis\unins000.exe";
        let backend = FakeSelfUninstallBackend::installed(uninstaller);
        let (result, output, error) = execute(&["--uninstall", "--quiet"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert_eq!(*backend.cleaned.borrow(), 1);
        assert!(backend.launched.borrow().is_empty());
        assert!(output.is_empty());
        assert!(error.is_empty());

        let backend = FakeSelfUninstallBackend::installed(uninstaller);
        let (result, output, _) =
            execute(&["--uninstall", "--quiet", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["quiet"], true);
        assert_eq!(value["installed"], true);
        assert_eq!(value["uninstaller_started"], false);
        assert_eq!(value["cleanup"]["preserved_backups"], true);
        assert!(backend.launched.borrow().is_empty());

        let backend = FakeSelfUninstallBackend::portable();
        let (result, output, _) = execute(
            &["--uninstall", "--quiet", "--dry-run"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Dry run: nothing was changed."));
        assert_eq!(*backend.cleaned.borrow(), 0);
    }

    #[test]
    fn self_uninstall_reports_cleanup_failure_and_requires_a_mode() {
        let backend = FakeSelfUninstallBackend::failing();
        let (result, _, _) = execute(&["--uninstall", "--quiet"], &backend, "", false);
        let error = result.expect_err("cleanup failure");
        assert!(
            error
                .to_string()
                .contains("removing unis application data failed")
        );

        let backend = FakeSelfUninstallBackend::portable();
        let (result, _, _) = execute(&[], &backend, "", false);
        assert!(result.is_err());
    }

    struct OwnerBackend {
        apps: Vec<InstalledApp>,
        windows: Result<Vec<OwnerWindow>, PlatformError>,
        owner_windows_calls: RefCell<usize>,
        runner: FakeRunner,
        elevation: FakeElevation,
    }

    impl OwnerBackend {
        fn new(apps: Vec<InstalledApp>, windows: Result<Vec<OwnerWindow>, PlatformError>) -> Self {
            Self {
                apps,
                windows,
                owner_windows_calls: RefCell::new(0),
                runner: FakeRunner::exited(0),
                elevation: FakeElevation {
                    result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
                    calls: RefCell::new(Vec::new()),
                },
            }
        }
    }

    impl CliBackend for OwnerBackend {
        fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
            Ok(self.apps.clone())
        }

        fn runner(&self) -> &dyn ProcessRunner {
            &self.runner
        }

        fn elevation(&self) -> &dyn ElevationBroker {
            &self.elevation
        }

        fn scan(&self, _target: &str) -> Result<LeftoverPreviewSession, AppError> {
            Err(AppError::Platform(PlatformError::Unsupported))
        }

        fn scan_path(&self, path: &str) -> Result<LeftoverPreviewSession, AppError> {
            let report = unis_core::LeftoverReport {
                app_id: format!("assoc:{}", path.to_lowercase()),
                app_name: "Contoso Editor".to_string(),
                items: vec![unis_core::ClassifiedLeftover {
                    candidate: unis_core::LeftoverCandidate::filesystem(
                        r"C:\Program Files\Contoso",
                        unis_core::LeftoverSource::InstallLocation,
                        unis_core::OwnershipEvidence::NameMatch,
                        unis_core::PathFacts::default(),
                    ),
                    classification: LeftoverClass::NeedsReview,
                    reason: unis_core::LeftoverReason::NameMatchRequiresReview,
                    observed_size_bytes: Some(2048),
                }],
                diff: None,
            };
            Ok(LeftoverPreviewSession::from_report(&report))
        }

        fn clean(
            &self,
            _session: &LeftoverPreviewSession,
            _mode: CleanupMode,
        ) -> Result<CleanupOutcome, AppError> {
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

        fn list_owner_windows(&self) -> Result<Vec<OwnerWindow>, AppError> {
            *self.owner_windows_calls.borrow_mut() += 1;
            self.windows.clone().map_err(AppError::Platform)
        }

        fn lookup_owner_path(&self, path: &str) -> Result<OwnershipLookup, AppError> {
            Ok(unis_core::lookup_ownership(
                &self.apps,
                &OwnerObservation::path(path, false),
            ))
        }

        fn lookup_owner_window(&self, window: &OwnerWindow) -> Result<OwnershipLookup, AppError> {
            Ok(unis_core::lookup_ownership(
                &self.apps,
                &OwnerObservation::from_window(window),
            ))
        }
    }

    fn owner_backend() -> OwnerBackend {
        let mut contoso = app(InstallScope::Machine);
        contoso.name = "Contoso Editor".to_string();
        contoso.version = Some("2.4.1".to_string());
        contoso.publisher = Some("Contoso Labs".to_string());
        contoso.install_location = Some(PathBuf::from(r"C:\Program Files\Contoso"));
        OwnerBackend::new(vec![contoso], Ok(Vec::new()))
    }

    #[test]
    fn parses_owner_contract_flags() {
        assert!(matches!(
            parse_command(&["owner", "--path", r"C:\Program Files\Contoso"]),
            Command::Owner {
                path: Some(path),
                window: None,
                windows: false,
                json: false,
            } if path == r"C:\Program Files\Contoso"
        ));
        assert!(matches!(
            parse_command(&["owner", "--window", "4242", "--json"]),
            Command::Owner {
                path: None,
                window: Some(4242),
                windows: false,
                json: true,
            }
        ));
        assert!(matches!(
            parse_command(&["owner", "--windows"]),
            Command::Owner { windows: true, .. }
        ));
    }

    #[test]
    fn owner_path_reports_matches_and_json() {
        let backend = owner_backend();
        let (result, output, _) = execute(
            &["owner", "--path", r"C:\Program Files\Contoso\contoso.exe"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Possible owners (1):"), "{output}");
        assert!(
            output.contains("Contoso Editor (2.4.1, Contoso Labs)"),
            "{output}"
        );
        assert!(
            output.contains(r"evidence: registered_install_location - C:\Program Files\Contoso"),
            "{output}"
        );
        assert!(
            output.contains("app id: registry:hklm:64:Contoso"),
            "{output}"
        );
        assert!(!output.contains("Orphan candidate"), "{output}");

        let (result, output, _) = execute(
            &[
                "owner",
                "--path",
                r"C:\Program Files\Contoso\contoso.exe",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value["observation"]["kind"], "path");
        assert_eq!(value["matches"][0]["app_name"], "Contoso Editor");
        assert_eq!(
            value["matches"][0]["evidence"],
            "registered_install_location"
        );
        assert_eq!(value["matches"][0]["app_id"], "registry:hklm:64:Contoso");
    }

    #[test]
    fn owner_window_lookup_uses_listed_windows() {
        let window = OwnerWindow::new(
            "Contoso Editor - Untitled",
            4242,
            Some(PathBuf::from(r"C:\Program Files\Contoso\contoso.exe")),
        );
        let backend = {
            let mut backend = owner_backend();
            backend.windows = Ok(vec![window]);
            backend
        };

        let (result, output, _) = execute(&["owner", "--windows"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(
            output.contains(
                "4242\tContoso Editor - Untitled\tC:\\Program Files\\Contoso\\contoso.exe"
            ),
            "{output}"
        );
        let (result, output, _) = execute(&["owner", "--windows", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value[0]["process_id"], 4242);
        assert_eq!(value[0]["title"], "Contoso Editor - Untitled");

        let (result, output, _) = execute(&["owner", "--window", "4242"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        assert!(
            output.contains("Window: Contoso Editor - Untitled (contoso.exe)"),
            "{output}"
        );
        assert!(output.contains("Possible owners (1):"), "{output}");
        assert_eq!(*backend.owner_windows_calls.borrow(), 3);

        let (result, _, _) = execute(&["owner", "--window", "9999"], &backend, "", false);
        let error = result.expect_err("unknown window");
        assert!(
            error
                .to_string()
                .contains("no open window belongs to process 9999")
        );
    }

    #[test]
    fn owner_lookup_reports_orphan_candidates_and_errors() {
        let backend = owner_backend();
        let (result, output, _) = execute(
            &["owner", "--path", r"C:\ProgramData\Fabrikam\cache.dat"],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(
            output.contains("No installed app matches this item."),
            "{output}"
        );
        assert!(output.contains("Orphan candidate: Fabrikam"), "{output}");
        assert!(
            output.contains(r#"Review leftovers with: unis scan "Fabrikam""#),
            "{output}"
        );

        let (result, output, _) = execute(
            &[
                "owner",
                "--path",
                r"C:\ProgramData\Contoso Editor\cache.dat",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(result.expect("exit code"), 0);
        assert!(output.contains("Possible owners (1):"), "{output}");
        assert!(
            output.contains("evidence: name_match - Contoso Editor"),
            "{output}"
        );
        assert!(
            output.contains("Orphan candidate: Contoso Editor"),
            "{output}"
        );

        let (result, _, _) = execute(&["owner"], &backend, "", false);
        assert!(
            result
                .expect_err("missing selector")
                .to_string()
                .contains("pass exactly one of --path, --window, or --windows")
        );
        let (result, _, _) = execute(
            &["owner", "--path", "Contoso", "--windows"],
            &backend,
            "",
            false,
        );
        assert!(
            result
                .expect_err("conflicting selectors")
                .to_string()
                .contains("pass exactly one of --path, --window, or --windows")
        );

        let backend = OwnerBackend::new(Vec::new(), Err(PlatformError::OwnerLookupWindows));
        let (result, _, _) = execute(&["owner", "--windows"], &backend, "", false);
        assert!(
            result
                .expect_err("window enumeration failure")
                .to_string()
                .contains("open windows could not be listed")
        );
    }

    #[test]
    fn appx_packages_are_listed_and_direct_uninstall_to_windows_settings() {
        let mut store_app = app(InstallScope::CurrentUser);
        store_app.id = "appx:Contoso.Notes_8wekyb3d8bbwe".to_string();
        store_app.name = "Contoso Notes".to_string();
        store_app.uninstall_string = None;
        store_app.quiet_uninstall_string = None;
        store_app.source = AppSource::Appx {
            family_name: "Contoso.Notes_8wekyb3d8bbwe".to_string(),
            full_name: "Contoso.Notes_1.0.0.0_x64__8wekyb3d8bbwe".to_string(),
        };
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = FakeBackend {
            apps: vec![store_app],
            runner: &runner,
            elevation: &elevation,
        };

        let (result, output, _) = execute(&["list", "--json"], &backend, "", false);
        assert_eq!(result.expect("exit code"), 0);
        let value: serde_json::Value = serde_json::from_str(&output).expect("json");
        assert_eq!(value[0]["id"], "appx:Contoso.Notes_8wekyb3d8bbwe");
        assert_eq!(
            value[0]["source"]["Appx"]["family_name"],
            "Contoso.Notes_8wekyb3d8bbwe"
        );

        let (result, _, _) = execute(
            &["uninstall", "Contoso Notes", "--yes"],
            &backend,
            "",
            false,
        );
        let error = result.expect_err("AppX apps cannot be uninstalled directly");
        assert!(
            error
                .to_string()
                .contains("Microsoft Store and MSIX apps are managed in Windows Settings"),
            "{error}"
        );
        assert!(runner.calls.borrow().is_empty());
        assert!(elevation.calls.borrow().is_empty());
    }

    #[test]
    fn scan_path_supports_dry_run_json_and_conflicts_with_target_and_global() {
        let backend = owner_backend();
        let (result, output, _) = execute(
            &[
                "scan",
                "--path",
                r"C:\Users\Contoso\Desktop\Contoso.lnk",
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
        assert_eq!(value["preview"]["app_name"], "Contoso Editor");
        assert_eq!(value["preview"]["items"].as_array().unwrap().len(), 1);

        let conflict = Cli::try_parse_from([
            "unis",
            "scan",
            "Contoso",
            "--path",
            r"C:\Users\Contoso\Desktop\Contoso.lnk",
        ]);
        assert!(conflict.is_err());
    }

    #[test]
    fn info_force_plan_and_appx_dry_run_work_in_json() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let desktop = InstalledApp {
            id: "registry:hkcu:64:Contoso".to_string(),
            name: "Contoso App".to_string(),
            version: Some("1.0.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: Some(PathBuf::from(r"C:\Program Files\Contoso")),
            display_icon: None,
            uninstall_string: Some(r#""C:\Program Files\Contoso\uninst.exe""#.to_string()),
            quiet_uninstall_string: None,
            estimated_size_kb: Some(4096),
            install_date: Some("20260401".to_string()),
            source: unis_core::AppSource::Registry {
                hive: RegistryHive::CurrentUser,
                view: RegistryView::Registry64,
                key: "Contoso".to_string(),
            },
            install_scope: unis_core::InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        };
        let appx = InstalledApp {
            id: "appx:Contoso.Notes_abc".to_string(),
            name: "Contoso Notes".to_string(),
            version: Some("1.0.0.0".to_string()),
            publisher: Some("Contoso".to_string()),
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: unis_core::AppSource::Appx {
                family_name: "Contoso.Notes_abc".to_string(),
                full_name: "Contoso.Notes_1.0.0.0_x64__abc".to_string(),
            },
            install_scope: unis_core::InstallScope::CurrentUser,
            system_component: false,
            is_update: false,
        };
        let backend = FakeBackend {
            apps: vec![desktop, appx],
            runner: &runner,
            elevation: &elevation,
        };

        let (code, output, _) = execute(&["info", "Contoso App", "--json"], &backend, "", false);
        assert_eq!(code.expect("info exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("info json");
        assert_eq!(parsed["app"]["name"], "Contoso App");

        let (code, output, _) = execute(
            &["uninstall", "Contoso App", "--force", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(code.expect("force exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("force json");
        assert_eq!(parsed["app_name"], "Contoso App");

        let (code, output, _) = execute(
            &[
                "uninstall",
                "Contoso Notes",
                "--allow-high-risk",
                "--dry-run",
                "--json",
            ],
            &backend,
            "",
            false,
        );
        assert_eq!(code.expect("appx dry-run exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("appx json");
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["appx_full_name"], "Contoso.Notes_1.0.0.0_x64__abc");
    }

    #[test]
    fn update_command_outputs_verified_json_and_rejects_bad_channel() {
        struct UpdateFakeBackend<'a> {
            runner: &'a FakeRunner,
            elevation: &'a FakeElevation,
        }
        impl CliBackend for UpdateFakeBackend<'_> {
            fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError> {
                Ok(Vec::new())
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
            fn clean(
                &self,
                _session: &LeftoverPreviewSession,
                _mode: CleanupMode,
            ) -> Result<CleanupOutcome, AppError> {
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
            fn check_for_updates(
                &self,
                settings: &unis_core::UpdateSettings,
            ) -> Result<unis_core::UpdateCheckResult, AppError> {
                Ok(unis_core::UpdateCheckResult::UpToDate {
                    current_version: "0.1.0".to_string(),
                    channel: settings.channel,
                })
            }
        }

        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let backend = UpdateFakeBackend {
            runner: &runner,
            elevation: &elevation,
        };
        let (code, output, _) = execute(
            &["update", "--check", "--channel", "rc", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(code.expect("update exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("update json");
        assert_eq!(parsed["status"], "up-to-date");
        assert_eq!(parsed["channel"], "rc");

        let (bad, _, _) = execute(&["update", "--channel", "invalid"], &backend, "", false);
        assert!(bad.is_err());
    }

    #[test]
    fn m12_sweep_slim_and_runtimes_cli_contracts_work_in_json() {
        let runner = FakeRunner::exited(0);
        let elevation = FakeElevation {
            result: Ok(ElevatedRunOutcome::Exited { exit_code: 0 }),
            calls: RefCell::new(Vec::new()),
        };
        let mut desktop = app(InstallScope::CurrentUser);
        desktop.name = "Contoso Studio".to_string();
        let backend = FakeBackend {
            apps: vec![desktop],
            runner: &runner,
            elevation: &elevation,
        };

        let (code, output, _) = execute(&["sweep", "--dry-run", "--json"], &backend, "", false);
        assert_eq!(code.expect("sweep exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("sweep json");
        assert!(parsed.get("broken").is_some());

        let (code, output, _) = execute(
            &["slim", "Contoso Studio", "--include-config", "--json"],
            &backend,
            "",
            false,
        );
        assert_eq!(code.expect("slim exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("slim json");
        assert_eq!(parsed["app_name"], "Contoso Studio");
        assert_eq!(parsed["backup_by_default"], true);
        assert_eq!(parsed["include_config"], true);

        let (code, output, _) = execute(&["runtimes", "--json"], &backend, "", false);
        assert_eq!(code.expect("runtimes exit"), 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("runtimes json");
        assert!(parsed.is_array());
    }
}
