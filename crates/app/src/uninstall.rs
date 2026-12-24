//! Resolve applications, build uninstall plans and drive their execution.

use std::path::PathBuf;
use std::time::Duration;

use unis_core::{
    ElevationRequest, ExitOutcome, InstalledApp, JobState, JobTransitionError,
    PlannedUninstallCommand, UninstallJob, UninstallMode, UninstallPlan, UninstallResult,
    classify_exit_code,
};
use unis_platform::{
    ElevatedRunOutcome, ElevationBroker, PlatformError, ProcessObserver, ProcessRunOutcome,
    ProcessRunner, ProcessSpec, TimeoutDecision, WindowsElevationBroker, WindowsProcessRunner,
};

use crate::AppError;

pub trait UninstallObserver {
    fn state_changed(&mut self, _state: JobState) {}

    fn process_started(&mut self, _pid: u32) {}

    /// Polled while waiting; returning true stops waiting without terminating the process.
    fn should_stop_waiting(&mut self) -> bool {
        false
    }

    fn on_timeout(&mut self, _pid: u32, _timeout: Duration) -> TimeoutDecision {
        TimeoutDecision::StopWaiting
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopUninstallObserver;

impl UninstallObserver for NoopUninstallObserver {}

pub fn resolve_target<'a>(
    apps: &'a [InstalledApp],
    target: &str,
) -> Result<&'a InstalledApp, AppError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(AppError::TargetNotFound(String::new()));
    }

    if let Some(app) = apps.iter().find(|app| app.id.eq_ignore_ascii_case(target)) {
        return Ok(app);
    }

    let target_name = target.to_lowercase();
    let mut matches = apps
        .iter()
        .filter(|app| app.name.to_lowercase() == target_name);
    let first = matches
        .next()
        .ok_or_else(|| AppError::TargetNotFound(target.to_string()))?;
    if matches.next().is_some() {
        return Err(AppError::AmbiguousTarget);
    }
    Ok(first)
}

pub fn plan_uninstall(app: &InstalledApp, mode: UninstallMode) -> Result<UninstallPlan, AppError> {
    Ok(UninstallPlan::build(app, mode)?)
}

pub fn execute_uninstall(
    plan: &UninstallPlan,
    runner: &dyn ProcessRunner,
    elevation: &dyn ElevationBroker,
    timeout: Option<Duration>,
    observer: &mut dyn UninstallObserver,
) -> Result<UninstallResult, AppError> {
    let mut tracker = JobTracker::new(observer);
    tracker.transition(JobState::Preparing)?;

    let elevated = plan.requires_elevation;
    if elevated {
        tracker.transition(JobState::Elevating)?;
    }

    let mut process_observer = ProcessObserverAdapter {
        tracker: &mut tracker,
        transition_error: None,
    };

    let run_result = if elevated {
        let request = ElevationRequest::uninstall(plan.app_id.clone(), plan.mode);
        match elevation.run(&request, timeout, &mut process_observer) {
            Ok(ElevatedRunOutcome::Exited { exit_code }) => Ok(RunOutcome::Exited(exit_code)),
            Ok(ElevatedRunOutcome::LaunchFailed { code }) => Err(PlatformError::ProcessLaunch {
                code: code.unwrap_or(1),
            }),
            Ok(ElevatedRunOutcome::TimedOut {
                process_left_running,
            }) => Ok(RunOutcome::TimedOut {
                process_left_running,
            }),
            Ok(ElevatedRunOutcome::StoppedWaiting {
                process_left_running,
            }) => Ok(RunOutcome::StoppedWaiting {
                process_left_running,
            }),
            Err(PlatformError::ElevationCancelled) => Ok(RunOutcome::ElevationCancelled),
            Err(error) => Err(error),
        }
    } else {
        let spec = process_spec(plan);
        match runner.run(&spec, timeout, &mut process_observer) {
            Ok(ProcessRunOutcome::Exited { exit_code }) => Ok(RunOutcome::Exited(exit_code)),
            Ok(ProcessRunOutcome::TimedOut) => Ok(RunOutcome::TimedOut {
                process_left_running: true,
            }),
            Ok(ProcessRunOutcome::TerminatedAfterTimeout) => Ok(RunOutcome::TimedOut {
                process_left_running: false,
            }),
            Ok(ProcessRunOutcome::StoppedWaiting) => Ok(RunOutcome::StoppedWaiting {
                process_left_running: true,
            }),
            Err(error) => Err(error),
        }
    };

    let transition_error = process_observer.transition_error.take();
    drop(process_observer);
    if let Some(error) = transition_error {
        return Err(error);
    }

    match run_result {
        Ok(RunOutcome::ElevationCancelled) => {
            tracker.transition(JobState::Cancelled)?;
            Ok(UninstallResult {
                app_id: plan.app_id.clone(),
                app_name: plan.app_name.clone(),
                mode: plan.mode,
                outcome: ExitOutcome::UserCancelled,
                exit_code: None,
                elevated: true,
                process_left_running: false,
            })
        }
        Ok(RunOutcome::TimedOut {
            process_left_running,
        }) => {
            tracker.ensure_waiting_exit()?;
            tracker.transition(JobState::Failed)?;
            Ok(UninstallResult {
                app_id: plan.app_id.clone(),
                app_name: plan.app_name.clone(),
                mode: plan.mode,
                outcome: ExitOutcome::TimedOut,
                exit_code: None,
                elevated,
                process_left_running,
            })
        }
        Ok(RunOutcome::StoppedWaiting {
            process_left_running,
        }) => {
            tracker.ensure_waiting_exit()?;
            tracker.transition(final_state(ExitOutcome::WaitCancelled))?;
            Ok(UninstallResult {
                app_id: plan.app_id.clone(),
                app_name: plan.app_name.clone(),
                mode: plan.mode,
                outcome: ExitOutcome::WaitCancelled,
                exit_code: None,
                elevated,
                process_left_running,
            })
        }
        Ok(RunOutcome::Exited(exit_code)) => {
            tracker.ensure_waiting_exit()?;
            let outcome = classify_exit_code(exit_code);
            tracker.transition(final_state(outcome))?;
            Ok(UninstallResult {
                app_id: plan.app_id.clone(),
                app_name: plan.app_name.clone(),
                mode: plan.mode,
                outcome,
                exit_code: Some(exit_code),
                elevated,
                process_left_running: false,
            })
        }
        Err(error) => {
            tracker.transition(JobState::Failed)?;
            if !elevated && error == PlatformError::ElevationRequired {
                Err(AppError::PerUserElevationRequired)
            } else {
                Err(error.into())
            }
        }
    }
}

/// Execute an uninstall plan with the real Windows process runner and
/// elevation broker.
pub fn execute_uninstall_system(
    plan: &UninstallPlan,
    timeout: Option<Duration>,
    observer: &mut dyn UninstallObserver,
) -> Result<UninstallResult, AppError> {
    execute_uninstall(
        plan,
        &WindowsProcessRunner,
        &WindowsElevationBroker,
        timeout,
        observer,
    )
}

/// Format the command line an uninstall plan will run, for preview in the UI.
pub fn describe_uninstall_command(plan: &UninstallPlan) -> String {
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

pub(crate) fn process_spec(plan: &UninstallPlan) -> ProcessSpec {
    match &plan.command {
        PlannedUninstallCommand::Msi { product_code } => {
            let mut args = vec!["/x".to_string(), product_code.clone()];
            if plan.mode == UninstallMode::Silent {
                args.push("/qn".to_string());
                args.push("/norestart".to_string());
            }
            ProcessSpec::new("msiexec.exe", args)
        }
        PlannedUninstallCommand::Exe { program, args } => {
            ProcessSpec::new(PathBuf::from(program), args.clone())
        }
    }
}

enum RunOutcome {
    Exited(u32),
    TimedOut { process_left_running: bool },
    StoppedWaiting { process_left_running: bool },
    ElevationCancelled,
}

fn final_state(outcome: ExitOutcome) -> JobState {
    match outcome {
        ExitOutcome::Success | ExitOutcome::SuccessRebootRequired => JobState::Succeeded,
        ExitOutcome::UserCancelled | ExitOutcome::WaitCancelled => JobState::Cancelled,
        ExitOutcome::Failed | ExitOutcome::TimedOut => JobState::Failed,
    }
}

struct JobTracker<'a> {
    job: UninstallJob,
    observer: &'a mut dyn UninstallObserver,
}

impl<'a> JobTracker<'a> {
    fn new(observer: &'a mut dyn UninstallObserver) -> Self {
        observer.state_changed(JobState::Queued);
        Self {
            job: UninstallJob::new(),
            observer,
        }
    }

    fn transition(&mut self, next: JobState) -> Result<(), AppError> {
        self.job
            .transition(next)
            .map_err(|_: JobTransitionError| AppError::InvalidJobTransition)?;
        self.observer.state_changed(next);
        Ok(())
    }

    fn ensure_waiting_exit(&mut self) -> Result<(), AppError> {
        if matches!(self.job.state(), JobState::Preparing | JobState::Elevating) {
            self.transition(JobState::Running)?;
            self.transition(JobState::WaitingExit)?;
        }
        Ok(())
    }
}

struct ProcessObserverAdapter<'a, 'b> {
    tracker: &'a mut JobTracker<'b>,
    transition_error: Option<AppError>,
}

impl ProcessObserver for ProcessObserverAdapter<'_, '_> {
    fn on_started(&mut self, pid: u32) {
        if let Err(error) = self
            .tracker
            .transition(JobState::Running)
            .and_then(|()| self.tracker.transition(JobState::WaitingExit))
        {
            self.transition_error = Some(error);
            return;
        }
        self.tracker.observer.process_started(pid);
    }

    fn on_timeout(&mut self, pid: u32, timeout: Duration) -> TimeoutDecision {
        self.tracker.observer.on_timeout(pid, timeout)
    }

    fn should_stop_waiting(&mut self) -> bool {
        self.tracker.observer.should_stop_waiting()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use unis_core::{AppSource, InstallScope, RegistryHive, RegistryView};
    use unis_platform::PlatformError;

    use super::*;

    fn app(id: &str, name: &str, scope: InstallScope) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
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
                key: name.to_string(),
            },
            install_scope: scope,
            system_component: false,
            is_update: false,
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        states: Vec<JobState>,
        pids: Vec<u32>,
        stop_waiting: bool,
    }

    impl UninstallObserver for RecordingObserver {
        fn state_changed(&mut self, state: JobState) {
            self.states.push(state);
        }

        fn process_started(&mut self, pid: u32) {
            self.pids.push(pid);
        }

        fn should_stop_waiting(&mut self) -> bool {
            self.stop_waiting
        }
    }

    struct FakeRunner {
        result: Result<ProcessRunOutcome, PlatformError>,
        calls: RefCell<Vec<ProcessSpec>>,
    }

    impl FakeRunner {
        fn exited(code: u32) -> Self {
            Self {
                result: Ok(ProcessRunOutcome::Exited { exit_code: code }),
                calls: RefCell::new(Vec::new()),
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
            if self.result.is_ok() {
                observer.on_started(4242);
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
                observer.on_started(9001);
            }
            self.result.clone()
        }
    }

    fn fake_elevation(result: Result<ElevatedRunOutcome, PlatformError>) -> FakeElevation {
        FakeElevation {
            result,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn plan_for(app: &InstalledApp, mode: UninstallMode) -> UninstallPlan {
        UninstallPlan::build(app, mode).expect("plan")
    }

    #[test]
    fn resolves_by_id_then_exact_case_insensitive_name() {
        let apps = vec![
            app(
                "registry:hkcu:64:Contoso",
                "Contoso App",
                InstallScope::CurrentUser,
            ),
            app("registry:hkcu:64:Other", "Other", InstallScope::CurrentUser),
            app(
                "registry:hkcu:64:Cafe",
                "Café App",
                InstallScope::CurrentUser,
            ),
        ];

        assert_eq!(
            resolve_target(&apps, "REGISTRY:hkcu:64:Contoso")
                .expect("id match")
                .name,
            "Contoso App"
        );
        assert_eq!(
            resolve_target(&apps, "contoso app").expect("name match").id,
            "registry:hkcu:64:Contoso"
        );
        assert_eq!(
            resolve_target(&apps, "CAFÉ APP")
                .expect("unicode name match")
                .id,
            "registry:hkcu:64:Cafe"
        );
        assert!(matches!(
            resolve_target(&apps, "Missing"),
            Err(AppError::TargetNotFound(_))
        ));
    }

    #[test]
    fn rejects_ambiguous_names() {
        let apps = vec![
            app(
                "registry:hkcu:64:One",
                "Contoso App",
                InstallScope::CurrentUser,
            ),
            app(
                "registry:hkcu:64:Two",
                "contoso app",
                InstallScope::CurrentUser,
            ),
        ];
        assert!(matches!(
            resolve_target(&apps, "Contoso App"),
            Err(AppError::AmbiguousTarget)
        ));
    }

    #[test]
    fn executes_direct_exe_and_updates_states() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Silent);
        let runner = FakeRunner::exited(0);
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));
        let mut observer = RecordingObserver::default();

        let result =
            execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");

        assert_eq!(result.outcome, ExitOutcome::Success);
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.elevated);
        assert_eq!(
            observer.states,
            [
                JobState::Queued,
                JobState::Preparing,
                JobState::Running,
                JobState::WaitingExit,
                JobState::Succeeded,
            ]
        );
        assert_eq!(observer.pids, [4242]);
        assert!(elevation.calls.borrow().is_empty());
        let calls = runner.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args, ["/S"]);
    }

    #[test]
    fn maps_msi_silent_plan_to_canonical_arguments() {
        let mut app = app(
            "msi:{abcdef01-2345-6789-abcd-ef0123456789}",
            "Contoso MSI",
            InstallScope::CurrentUser,
        );
        app.source = AppSource::Msi {
            product_code: "{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_string(),
        };
        let plan = plan_for(&app, UninstallMode::Silent);

        let spec = process_spec(&plan);

        assert_eq!(spec.program, PathBuf::from("msiexec.exe"));
        assert_eq!(
            spec.args,
            [
                "/x",
                "{ABCDEF01-2345-6789-ABCD-EF0123456789}",
                "/qn",
                "/norestart",
            ]
        );
    }

    #[test]
    fn machine_scope_executes_through_elevation_broker() {
        let app = app(
            "registry:hklm:64:Contoso",
            "Contoso App",
            InstallScope::Machine,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner::exited(0);
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 1641 }));
        let mut observer = RecordingObserver::default();

        let result =
            execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");

        assert_eq!(result.outcome, ExitOutcome::SuccessRebootRequired);
        assert_eq!(result.exit_code, Some(1641));
        assert!(result.elevated);
        assert!(runner.calls.borrow().is_empty());
        assert_eq!(elevation.calls.borrow().len(), 1);
        assert_eq!(
            elevation.calls.borrow()[0],
            ElevationRequest::uninstall(app.id.clone(), UninstallMode::Interactive)
        );
    }

    #[test]
    fn uac_cancel_is_user_cancelled_not_failure() {
        let app = app(
            "registry:hklm:64:Contoso",
            "Contoso App",
            InstallScope::Machine,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner::exited(0);
        let elevation = fake_elevation(Err(PlatformError::ElevationCancelled));
        let mut observer = RecordingObserver::default();

        let result =
            execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");

        assert_eq!(result.outcome, ExitOutcome::UserCancelled);
        assert_eq!(result.exit_code, None);
        assert!(!result.process_left_running);
        assert!(result.elevated);
        assert_eq!(
            observer.states,
            [
                JobState::Queued,
                JobState::Preparing,
                JobState::Elevating,
                JobState::Cancelled,
            ]
        );
    }

    #[test]
    fn maps_user_scope_exit_codes() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));

        for (code, outcome) in [
            (1602, ExitOutcome::UserCancelled),
            (1603, ExitOutcome::Failed),
            (3010, ExitOutcome::SuccessRebootRequired),
        ] {
            let runner = FakeRunner::exited(code);
            let mut observer = RecordingObserver::default();
            let result =
                execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");
            assert_eq!(result.outcome, outcome);
            assert_eq!(result.exit_code, Some(code));
        }
    }

    #[test]
    fn timeout_produces_timed_out_result_without_forcing_termination() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner {
            result: Ok(ProcessRunOutcome::TimedOut),
            calls: RefCell::new(Vec::new()),
        };
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));
        let mut observer = RecordingObserver::default();

        let result = execute_uninstall(
            &plan,
            &runner,
            &elevation,
            Some(Duration::from_secs(1)),
            &mut observer,
        )
        .expect("result");

        assert_eq!(result.outcome, ExitOutcome::TimedOut);
        assert_eq!(result.exit_code, None);
        assert!(result.process_left_running);
        assert_eq!(observer.states.last().copied(), Some(JobState::Failed));
    }

    #[test]
    fn terminated_after_timeout_reports_process_not_left_running() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner {
            result: Ok(ProcessRunOutcome::TerminatedAfterTimeout),
            calls: RefCell::new(Vec::new()),
        };
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));
        let mut observer = RecordingObserver::default();

        let result = execute_uninstall(
            &plan,
            &runner,
            &elevation,
            Some(Duration::from_secs(1)),
            &mut observer,
        )
        .expect("result");

        assert_eq!(result.outcome, ExitOutcome::TimedOut);
        assert!(!result.process_left_running);
    }

    #[test]
    fn stop_waiting_reports_wait_cancelled_without_termination() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        struct CancellingRunner {
            calls: RefCell<Vec<ProcessSpec>>,
        }
        impl ProcessRunner for CancellingRunner {
            fn run(
                &self,
                spec: &ProcessSpec,
                _timeout: Option<Duration>,
                observer: &mut dyn ProcessObserver,
            ) -> Result<ProcessRunOutcome, PlatformError> {
                self.calls.borrow_mut().push(spec.clone());
                observer.on_started(4242);
                if observer.should_stop_waiting() {
                    Ok(ProcessRunOutcome::StoppedWaiting)
                } else {
                    Ok(ProcessRunOutcome::Exited { exit_code: 0 })
                }
            }
        }
        let runner = CancellingRunner {
            calls: RefCell::new(Vec::new()),
        };
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));
        let mut observer = RecordingObserver {
            stop_waiting: true,
            ..RecordingObserver::default()
        };

        let result =
            execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");

        assert_eq!(result.outcome, ExitOutcome::WaitCancelled);
        assert_eq!(result.exit_code, None);
        assert!(result.process_left_running);
        assert_eq!(runner.calls.borrow().len(), 1);
        assert_eq!(
            observer.states,
            [
                JobState::Queued,
                JobState::Preparing,
                JobState::Running,
                JobState::WaitingExit,
                JobState::Cancelled,
            ]
        );
    }

    #[test]
    fn elevated_stop_waiting_reports_wait_cancelled_with_process_running() {
        let app = app(
            "registry:hklm:64:Contoso",
            "Contoso App",
            InstallScope::Machine,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner::exited(0);
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::StoppedWaiting {
            process_left_running: true,
        }));
        let mut observer = RecordingObserver::default();

        let result =
            execute_uninstall(&plan, &runner, &elevation, None, &mut observer).expect("result");

        assert_eq!(result.outcome, ExitOutcome::WaitCancelled);
        assert!(result.elevated);
        assert!(result.process_left_running);
        assert_eq!(observer.states.last().copied(), Some(JobState::Cancelled));
    }

    #[test]
    fn unexpected_elevation_required_is_not_retried() {
        let app = app(
            "registry:hkcu:64:Contoso",
            "Contoso App",
            InstallScope::CurrentUser,
        );
        let plan = plan_for(&app, UninstallMode::Interactive);
        let runner = FakeRunner {
            result: Err(PlatformError::ElevationRequired),
            calls: RefCell::new(Vec::new()),
        };
        let elevation = fake_elevation(Ok(ElevatedRunOutcome::Exited { exit_code: 0 }));
        let mut observer = RecordingObserver::default();

        let result = execute_uninstall(&plan, &runner, &elevation, None, &mut observer);

        assert!(matches!(result, Err(AppError::PerUserElevationRequired)));
        assert!(elevation.calls.borrow().is_empty());
        assert_eq!(observer.states.last().copied(), Some(JobState::Failed));
    }
}
