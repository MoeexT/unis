//! Command-line interface for unis.

use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::bail;
use clap::{Parser, Subcommand};
use serde::Serialize;
use unis_app::{AppError, execute_uninstall, plan_uninstall, resolve_target};
use unis_core::{
    ExitOutcome, InstalledApp, JobState, PlannedUninstallCommand, UninstallMode, UninstallPlan,
    UninstallResult,
};
use unis_platform::{
    ElevationBroker, ProcessRunner, TimeoutDecision, WindowsElevationBroker, WindowsProcessRunner,
};

const DEFAULT_TIMEOUT_SECONDS: u64 = 30 * 60;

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
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Restore a previous cleanup from the quarantine.
    Restore {
        /// Backup identifier shown by `scan`.
        backup_id: String,
    },
}

trait CliBackend {
    fn list_installed(&self) -> Result<Vec<InstalledApp>, AppError>;

    fn runner(&self) -> &dyn ProcessRunner;

    fn elevation(&self) -> &dyn ElevationBroker;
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
                    write_json_output(io.output, true, &plan, None)?;
                } else {
                    write_plan(io.output, &plan)?;
                }
                return Ok(0);
            }

            if !json {
                write_plan(io.error, &plan)?;
            }
            if !yes && !confirm(io)? {
                let result = UninstallResult::cancelled_before_start(&plan);
                write_result(io, json, &plan, &result)?;
                return Ok(exit_code_for_result(&result));
            }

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
            write_result(io, json, &plan, &result)?;
            Ok(exit_code_for_result(&result))
        }
        Command::Scan { .. } | Command::Restore { .. } => {
            bail!("not implemented yet")
        }
    }
}

fn confirm(io: &mut CliIo<'_>) -> anyhow::Result<bool> {
    if !io.terminal_input {
        bail!("confirmation required; pass --yes to skip it");
    }
    write!(io.error, "Proceed with uninstall? [y/N] ")?;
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
}

fn write_result(
    io: &mut CliIo<'_>,
    json: bool,
    plan: &UninstallPlan,
    result: &UninstallResult,
) -> anyhow::Result<()> {
    if json {
        write_json_output(io.output, false, plan, Some(result))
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
) -> anyhow::Result<()> {
    let value = UninstallOutput {
        dry_run,
        plan,
        result,
    };
    serde_json::to_writer_pretty(&mut *output, &value)?;
    writeln!(output)?;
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
        ExitOutcome::UserCancelled => 1602,
        ExitOutcome::Failed | ExitOutcome::TimedOut => 1603,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::Cursor;

    use clap::Parser;
    use unis_core::{
        AppSource, ElevationRequest, ExitOutcome, InstallScope, RegistryHive, RegistryView,
    };
    use unis_platform::{
        ElevatedRunOutcome, PlatformError, ProcessObserver, ProcessRunOutcome, ProcessSpec,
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
}
