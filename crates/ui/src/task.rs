//! Persistent workspace tasks, independent of the dialog currently on screen.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use unis_app::{
    BrokenRefScanProgress, CleanupMode, CleanupProgress, LeftoverScanProgress,
    RuntimeAnalysisProgress,
};
use unis_core::{JobState, OwnerObservation, UninstallReceipt};

use crate::actions::UninstallProgress;

/// Visual tone shared by task outcomes and inline notices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Info,
    Success,
    Warning,
    Error,
}

/// What a task is doing right now; rendered as its phase and known counts.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskStage {
    Scan(LeftoverScanProgress),
    BrokenRefScan(BrokenRefScanProgress),
    RuntimeAnalysis(RuntimeAnalysisProgress),
    Uninstall {
        stage: UninstallProgress,
        pid: Option<u32>,
    },
    Cleanup {
        progress: CleanupProgress,
        mode: CleanupMode,
    },
    BackupRestore {
        backup_id: String,
        target_count: usize,
    },
    BackupDelete {
        backup_id: String,
    },
    AppxRemove {
        app_name: String,
        full_name: String,
    },
    BatchUninstall {
        current_index: usize,
        total: usize,
        current_app: String,
    },
}

/// The real effect of requesting cancellation, shown next to the cancel action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelEffect {
    /// Read-only work stops at the current phase; partial results are discarded.
    Scan,
    /// Only unis stops waiting; the uninstaller keeps running.
    UninstallWait,
    /// Cleaning stops after the current item; completed items remain in backups.
    CleanupBackup,
    /// Cleaning stops after the current item; deleted items cannot be restored.
    CleanupPermanent,
    /// Operation cannot be cancelled mid-flight (restore, backup delete, AppX deploy).
    NotCancellable,
}

impl TaskStage {
    pub fn cancel_effect(&self) -> CancelEffect {
        match self {
            Self::Scan(_) | Self::BrokenRefScan(_) | Self::RuntimeAnalysis(_) => CancelEffect::Scan,
            Self::Uninstall { .. } => CancelEffect::UninstallWait,
            Self::Cleanup {
                mode: CleanupMode::Permanent,
                ..
            } => CancelEffect::CleanupPermanent,
            Self::Cleanup { .. } => CancelEffect::CleanupBackup,
            Self::BackupRestore { .. } | Self::BackupDelete { .. } | Self::AppxRemove { .. } => {
                CancelEffect::NotCancellable
            }
            Self::BatchUninstall { .. } => CancelEffect::UninstallWait,
        }
    }
}

/// A scan the user can retry after a cancelled or failed task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanRetry {
    Global,
    Target(String),
    BrokenRefs,
    Runtimes,
    Observation {
        observation: Box<OwnerObservation>,
        label: String,
    },
}

/// The one primary continuation offered after a task finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcomeAction {
    RetryScan(ScanRetry),
    ReviewLeftovers,
    ContinueCleanup,
    ViewBackups,
}

/// Terminal state kept in the workspace after a task finishes.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskOutcome {
    pub tone: NoticeTone,
    pub title: String,
    pub body: String,
    pub action: Option<TaskOutcomeAction>,
    pub receipt: Option<UninstallReceipt>,
}

impl TaskOutcome {
    pub fn new(tone: NoticeTone, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            tone,
            title: title.into(),
            body: body.into(),
            action: None,
            receipt: None,
        }
    }

    pub fn with_action(mut self, action: TaskOutcomeAction) -> Self {
        self.action = Some(action);
        self
    }

    pub fn with_retry(mut self, retry: ScanRetry) -> Self {
        self.action = Some(TaskOutcomeAction::RetryScan(retry));
        self
    }

    pub fn with_review(mut self) -> Self {
        self.action = Some(TaskOutcomeAction::ReviewLeftovers);
        self
    }

    pub fn with_continue_cleanup(mut self) -> Self {
        self.action = Some(TaskOutcomeAction::ContinueCleanup);
        self
    }

    pub fn with_backups(mut self) -> Self {
        self.action = Some(TaskOutcomeAction::ViewBackups);
        self
    }

    pub fn with_receipt(mut self, receipt: UninstallReceipt) -> Self {
        self.receipt = Some(receipt);
        self
    }
}

/// Handle returned when a task starts so callers can send commands and match events.
#[derive(Debug, Clone)]
pub struct TaskStart {
    pub id: u64,
    pub cancel: Arc<AtomicBool>,
}

pub struct ActiveTask {
    id: u64,
    title: String,
    stage: TaskStage,
    cancel: Arc<AtomicBool>,
    cancelling: bool,
}

impl ActiveTask {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn stage(&self) -> &TaskStage {
        &self.stage
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancelling
    }

    pub fn cancel_effect(&self) -> CancelEffect {
        self.stage.cancel_effect()
    }
}

/// The workspace's long-running work: at most one active task plus its last outcome.
///
/// Task state survives hiding the expanded view and never depends on a dialog staying open.
#[derive(Default)]
pub struct TaskBoard {
    next_id: u64,
    active: Option<ActiveTask>,
    outcome: Option<TaskOutcome>,
    expanded: bool,
    details_open: bool,
}

impl TaskBoard {
    pub fn active(&self) -> Option<&ActiveTask> {
        self.active.as_ref()
    }

    pub fn outcome(&self) -> Option<&TaskOutcome> {
        self.outcome.as_ref()
    }

    pub fn has_bar(&self) -> bool {
        self.active.is_some() || self.outcome.is_some()
    }

    /// True while the expanded task dock (or an outcome) occupies the workspace.
    pub fn dock_visible(&self) -> bool {
        self.outcome.is_some() || (self.active.is_some() && self.expanded)
    }

    /// True while a running task is collapsed to the persistent strip.
    pub fn strip_visible(&self) -> bool {
        self.active.is_some() && self.outcome.is_none() && !self.expanded
    }

    pub fn details_open(&self) -> bool {
        self.details_open
    }

    /// Whether the task view was expanded when the current task ended.
    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn toggle_details(&mut self) -> bool {
        if self.active.is_none() && self.outcome.is_none() {
            return false;
        }
        self.details_open = !self.details_open;
        true
    }

    /// Start a new task, replacing any previous task or outcome.
    pub fn start(&mut self, title: impl Into<String>, stage: TaskStage) -> TaskStart {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let cancel = Arc::new(AtomicBool::new(false));
        self.active = Some(ActiveTask {
            id: self.next_id,
            title: title.into(),
            stage,
            cancel: cancel.clone(),
            cancelling: false,
        });
        self.outcome = None;
        self.expanded = true;
        self.details_open = false;
        TaskStart {
            id: self.next_id,
            cancel,
        }
    }

    /// Start the next phase without reopening a task view the user deliberately hid.
    pub fn start_preserving_view(
        &mut self,
        title: impl Into<String>,
        stage: TaskStage,
    ) -> TaskStart {
        let expanded = self.expanded;
        let start = self.start(title, stage);
        self.expanded = expanded;
        start
    }

    pub fn apply_progress(&mut self, id: u64, stage: TaskStage) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if active.id != id || active.cancelling || active.stage == stage {
            return false;
        }
        active.stage = stage;
        true
    }

    /// Apply cleanup progress while keeping the cleanup mode the task started with.
    pub fn apply_cleanup_progress(&mut self, id: u64, progress: CleanupProgress) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if active.id != id || active.cancelling {
            return false;
        }
        let TaskStage::Cleanup {
            progress: current, ..
        } = &mut active.stage
        else {
            return false;
        };
        if *current == progress {
            return false;
        }
        *current = progress;
        true
    }

    /// Apply uninstall progress with the wait-only cancellation semantics kept intact.
    pub fn apply_uninstall_progress(&mut self, id: u64, progress: UninstallProgress) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if active.id != id {
            return false;
        }
        let TaskStage::Uninstall { stage, pid } = &mut active.stage else {
            return false;
        };
        match progress {
            UninstallProgress::ProcessStarted { pid: process_id } => {
                if active.cancelling || *pid == Some(process_id) {
                    return false;
                }
                *pid = Some(process_id);
                *stage = UninstallProgress::State(JobState::WaitingExit);
                true
            }
            UninstallProgress::CapturingBaseline => {
                if active.cancelling || *stage == progress {
                    return false;
                }
                *stage = progress;
                true
            }
            UninstallProgress::State(state) => {
                if active.cancelling
                    || matches!(
                        state,
                        JobState::Succeeded | JobState::Failed | JobState::Cancelled
                    )
                {
                    return false;
                }
                let next = UninstallProgress::State(state);
                if *stage == next {
                    return false;
                }
                *stage = next;
                true
            }
        }
    }

    /// Request cancellation for the active task; returns false when it is stale or already cancelling.
    pub fn request_cancel(&mut self, id: u64) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if active.id != id || active.cancelling {
            return false;
        }
        active.cancelling = true;
        active.cancel.store(true, Ordering::SeqCst);
        true
    }

    /// Collapse the expanded task view while keeping the task running in the strip.
    pub fn hide(&mut self) -> bool {
        if self.active.is_none() || self.outcome.is_some() || !self.expanded {
            return false;
        }
        self.expanded = false;
        true
    }

    /// Reopen the expanded task view from the strip.
    pub fn show(&mut self) -> bool {
        if self.active.is_none() || self.outcome.is_some() || self.expanded {
            return false;
        }
        self.expanded = true;
        true
    }

    /// Clear the active task if it still matches `id`.
    pub fn finish(&mut self, id: u64) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        if active.id != id {
            return false;
        }
        self.active = None;
        self.details_open = false;
        true
    }

    /// Clear the matching active task and keep its outcome visible in the workspace.
    pub fn finish_with_outcome(&mut self, id: u64, outcome: TaskOutcome) -> bool {
        if !self.finish(id) {
            return false;
        }
        self.show_outcome(outcome);
        true
    }

    /// Show a terminal outcome without tying it to a running task.
    pub fn show_outcome(&mut self, outcome: TaskOutcome) {
        self.active = None;
        self.outcome = Some(outcome);
        self.expanded = true;
        self.details_open = false;
    }

    pub fn dismiss_outcome(&mut self) -> bool {
        if self.outcome.take().is_none() {
            return false;
        }
        self.expanded = false;
        self.details_open = false;
        true
    }

    /// Drop both the active task and any outcome, e.g. when the workspace context resets.
    pub fn clear(&mut self) {
        self.active = None;
        self.outcome = None;
        self.expanded = false;
        self.details_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unis_app::CleanupPhase;
    use unis_core::JobState;

    fn scan_stage(entries: usize) -> TaskStage {
        TaskStage::Scan(LeftoverScanProgress {
            entries_examined: entries,
            ..LeftoverScanProgress::default()
        })
    }

    #[test]
    fn hiding_a_task_keeps_it_running_and_reopenable() {
        let mut board = TaskBoard::default();
        let start = board.start("Scanning…", scan_stage(0));
        assert!(board.dock_visible() && !board.strip_visible());

        assert!(board.hide());
        assert!(board.strip_visible() && !board.dock_visible());
        assert!(board.active().is_some());
        assert!(board.apply_progress(start.id, scan_stage(12)));
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&scan_stage(12))
        );

        assert!(board.show());
        assert!(board.dock_visible());
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&scan_stage(12))
        );
        assert!(
            !start.cancel.load(Ordering::SeqCst),
            "hiding is not cancelling"
        );
    }

    #[test]
    fn cancellation_sets_the_flag_once_and_ignores_later_progress() {
        let mut board = TaskBoard::default();
        let start = board.start("Cleaning…", scan_stage(3));
        assert!(board.request_cancel(start.id));
        assert!(start.cancel.load(Ordering::SeqCst));
        assert!(board.active().expect("active").is_cancelling());
        assert!(
            !board.request_cancel(start.id),
            "a second request is a no-op"
        );
        assert!(!board.apply_progress(start.id, scan_stage(9)));
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&scan_stage(3))
        );
        assert_eq!(
            board.active().expect("active").cancel_effect(),
            CancelEffect::Scan
        );
    }

    #[test]
    fn cancel_effect_matches_the_stage_and_mode() {
        assert_eq!(scan_stage(0).cancel_effect(), CancelEffect::Scan);
        assert_eq!(
            TaskStage::BrokenRefScan(BrokenRefScanProgress::default()).cancel_effect(),
            CancelEffect::Scan
        );
        assert_eq!(
            TaskStage::RuntimeAnalysis(RuntimeAnalysisProgress::default()).cancel_effect(),
            CancelEffect::Scan
        );
        let uninstall = TaskStage::Uninstall {
            stage: UninstallProgress::State(JobState::WaitingExit),
            pid: Some(42),
        };
        assert_eq!(uninstall.cancel_effect(), CancelEffect::UninstallWait);
        let progress = CleanupProgress {
            phase: CleanupPhase::Capturing,
            completed_targets: 1,
            total_targets: 3,
        };
        assert_eq!(
            TaskStage::Cleanup {
                progress,
                mode: CleanupMode::Backup,
            }
            .cancel_effect(),
            CancelEffect::CleanupBackup
        );
        assert_eq!(
            TaskStage::Cleanup {
                progress,
                mode: CleanupMode::Permanent,
            }
            .cancel_effect(),
            CancelEffect::CleanupPermanent
        );
    }

    #[test]
    fn uninstall_progress_keeps_the_process_id_and_wait_only_semantics() {
        let mut board = TaskBoard::default();
        let start = board.start(
            "Uninstalling…",
            TaskStage::Uninstall {
                stage: UninstallProgress::CapturingBaseline,
                pid: None,
            },
        );
        assert!(
            board.apply_uninstall_progress(
                start.id,
                UninstallProgress::ProcessStarted { pid: 4242 }
            )
        );
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&TaskStage::Uninstall {
                stage: UninstallProgress::State(JobState::WaitingExit),
                pid: Some(4242),
            })
        );
        assert!(board.request_cancel(start.id));
        assert!(
            !board.apply_uninstall_progress(start.id, UninstallProgress::State(JobState::Running))
        );
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&TaskStage::Uninstall {
                stage: UninstallProgress::State(JobState::WaitingExit),
                pid: Some(4242),
            })
        );
    }

    #[test]
    fn stale_task_events_cannot_change_a_newer_task() {
        let mut board = TaskBoard::default();
        let first = board.start("First", scan_stage(0));
        let second = board.start("Second", scan_stage(0));
        assert!(!board.apply_progress(first.id, scan_stage(5)));
        assert!(!board.request_cancel(first.id));
        assert!(!board.finish(first.id));
        assert!(!first.cancel.load(Ordering::SeqCst));
        assert_eq!(board.active().map(|task| task.title()), Some("Second"));
        assert!(board.apply_progress(second.id, scan_stage(7)));
    }

    #[test]
    fn outcomes_replace_the_task_and_stay_until_dismissed() {
        let mut board = TaskBoard::default();
        let start = board.start("Cleaning…", scan_stage(0));
        let outcome = TaskOutcome::new(NoticeTone::Success, "Cleaned", "3 items kept in backups")
            .with_backups();
        assert!(board.finish_with_outcome(start.id, outcome.clone()));
        assert!(board.active().is_none());
        assert_eq!(board.outcome(), Some(&outcome));
        assert_eq!(outcome.action, Some(TaskOutcomeAction::ViewBackups));
        assert!(board.dock_visible());
        assert!(
            !board.hide(),
            "an outcome is dismissed, not collapsed to a strip"
        );
        assert!(board.dismiss_outcome());
        assert!(!board.has_bar());
        assert!(!board.dismiss_outcome());
    }

    #[test]
    fn a_failed_or_cancelled_finish_is_ignored_for_a_replaced_task() {
        let mut board = TaskBoard::default();
        let first = board.start("First", scan_stage(0));
        let second = board.start("Second", scan_stage(0));
        assert!(!board.finish_with_outcome(
            first.id,
            TaskOutcome::new(NoticeTone::Error, "Old failure", "")
        ));
        assert!(board.outcome().is_none());
        assert_eq!(board.active().map(|task| task.title()), Some("Second"));
        assert!(board.finish(second.id));
        assert!(!board.has_bar());
    }

    #[test]
    fn a_chained_task_keeps_a_collapsed_view_without_losing_its_context() {
        let mut board = TaskBoard::default();
        let first = board.start("Uninstalling", scan_stage(1));
        assert!(board.hide());
        assert!(board.finish(first.id));
        let second = board.start_preserving_view("Scanning", scan_stage(2));
        assert!(board.strip_visible());
        assert!(!board.is_expanded());
        assert!(board.apply_progress(second.id, scan_stage(3)));
        assert_eq!(
            board.active().map(|task| task.stage()),
            Some(&scan_stage(3))
        );
    }

    #[test]
    fn hiding_and_showing_restores_expanded_details() {
        let mut board = TaskBoard::default();
        board.start("Scanning", scan_stage(0));
        assert!(board.toggle_details());
        assert!(board.hide());
        assert!(board.details_open());
        assert!(board.show());
        assert!(board.details_open());
        assert!(board.dock_visible());
    }
}
